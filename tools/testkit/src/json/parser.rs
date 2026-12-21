//! The reader.

use super::{JsonError, JsonErrorKind, Member, Number, Value};
use std::borrow::Cow;

/// The number of arrays and objects that may be open at one place of a
/// text, one inside the other (RFC 8259, section 9, lets an implementation
/// set such a limit; phase plan E0, 2.2 sets it to 64).
// mutant-equivalent: not equivalent, but out of reach of the cap:
// `json::parser::tests::nesting_of_64_is_accepted_and_of_65_is_rejected`,
// the strict and the writer's tests of 64 and 65 fail on `64` to `65`
// (checked by hand, 2026-12-13); the cheaper covering tests fill the
// 0.2 s of CPU a mutant may spend (user's decision of 2026-12-11).
pub const MAX_DEPTH: usize = 64;

/// Reads one JSON text of at most `max_bytes` bytes.
pub fn parse_within(text: &[u8], max_bytes: usize) -> Result<Value<'_>, JsonError> {
    if text.len() > max_bytes {
        return Err(JsonError {
            offset: max_bytes,
            kind: JsonErrorKind::TooLong,
        });
    }
    parse(text)
}

/// Reads one JSON text.
pub fn parse(text: &[u8]) -> Result<Value<'_>, JsonError> {
    // Section 8.1: the text must be UTF-8. Checked once, in one pass, so
    // that everything after it works on characters.
    let text = std::str::from_utf8(text).map_err(|error| JsonError {
        offset: error.valid_up_to(),
        kind: JsonErrorKind::InvalidUtf8,
    })?;
    // Section 8.1 lets a parser ignore a byte order mark; this one does
    // not (row RFC8259:8.1:3).
    if text.starts_with('\u{FEFF}') {
        return Err(JsonError {
            offset: 0,
            kind: JsonErrorKind::ByteOrderMark,
        });
    }
    let mut parser = Parser {
        text,
        bytes: text.as_bytes(),
        pos: 0,
    };
    parser.text()
}

/// The text, its bytes, and the offset of the next byte to read.
struct Parser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

/// An open array or object. What it holds so far stands on one of two
/// stacks that all open arrays and objects share, from `start` to the end:
/// the elements of arrays on one, the members of objects on the other.
enum Frame<'a> {
    Array {
        start: usize,
    },
    Object {
        start: usize,
        /// The name of the member whose value is being read, and the offset
        /// of that name.
        name: Cow<'a, str>,
        offset: usize,
    },
}

impl<'a> Parser<'a> {
    fn error<T>(&self, offset: usize, kind: JsonErrorKind) -> Result<T, JsonError> {
        Err(JsonError { offset, kind })
    }

    /// The text from `start` to `end`. Both are offsets of ASCII bytes the
    /// parser has read, or the end of the text, so both are character
    /// boundaries and the range is never out of bounds; the empty string is
    /// what a wrong offset would give instead of a panic.
    fn slice(&self, start: usize, end: usize) -> &'a str {
        self.text.get(start..end).unwrap_or_default()
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    /// `ws` (section 2).
    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }

    /// `JSON-text = ws value ws` (section 2).
    fn text(&mut self) -> Result<Value<'a>, JsonError> {
        self.skip_ws();
        let value = self.value()?;
        self.skip_ws();
        if self.pos < self.bytes.len() {
            return self.error(self.pos, JsonErrorKind::TrailingData);
        }
        Ok(value)
    }

    /// `value` (section 3). Arrays and objects are read without recursion:
    /// the open ones stand on `stack`, innermost last.
    ///
    /// What the open ones hold so far stands on `elements` and `members`,
    /// which they share; when one closes, its part is moved into a vector
    /// of exactly its length. A vector of its own for each open array or
    /// object, grown by doubling, would keep up to twice the room its
    /// elements need, and an object of five members would hold eight (phase
    /// plan E0, 5.2, the budget of `json_parse_1mib`).
    fn value(&mut self) -> Result<Value<'a>, JsonError> {
        let mut stack: Vec<Frame<'a>> = Vec::new();
        let mut elements: Vec<Value<'a>> = Vec::new();
        let mut members: Vec<Member<'a>> = Vec::new();
        loop {
            // A value begins at the next byte.
            let mut value = match self.peek() {
                None => return self.error(self.pos, JsonErrorKind::UnexpectedEnd),
                Some(b'n') => self.literal(b"null", Value::Null)?,
                Some(b't') => self.literal(b"true", Value::Bool(true))?,
                Some(b'f') => self.literal(b"false", Value::Bool(false))?,
                Some(b'-' | b'0'..=b'9') => self.number()?,
                Some(b'"') => Value::String(self.string()?),
                Some(b'[') => {
                    self.open(stack.len())?;
                    self.skip_ws();
                    if self.peek() != Some(b']') {
                        stack.push(Frame::Array {
                            start: elements.len(),
                        });
                        continue;
                    }
                    self.pos += 1;
                    Value::Array(Vec::new())
                }
                Some(b'{') => {
                    self.open(stack.len())?;
                    self.skip_ws();
                    if self.peek() != Some(b'}') {
                        let (name, offset) = self.name()?;
                        stack.push(Frame::Object {
                            start: members.len(),
                            name,
                            offset,
                        });
                        continue;
                    }
                    self.pos += 1;
                    Value::Object(Vec::new())
                }
                Some(_) => return self.error(self.pos, JsonErrorKind::ExpectedValue),
            };
            // The value is complete. It goes into the innermost open array
            // or object; if that ends here, it is the complete value in turn.
            loop {
                let Some(frame) = stack.last_mut() else {
                    return Ok(value);
                };
                self.skip_ws();
                match frame {
                    Frame::Array { start } => {
                        elements.push(value);
                        match self.peek() {
                            Some(b',') => {
                                self.pos += 1;
                                self.skip_ws();
                                break;
                            }
                            Some(b']') => {
                                self.pos += 1;
                                let start = *start;
                                stack.pop();
                                value = Value::Array(split_off_exact(
                                    &mut elements,
                                    start,
                                    stack.is_empty(),
                                ));
                            }
                            None => return self.error(self.pos, JsonErrorKind::UnexpectedEnd),
                            Some(_) => {
                                return self
                                    .error(self.pos, JsonErrorKind::ExpectedCommaOrEndOfArray);
                            }
                        }
                    }
                    Frame::Object {
                        start,
                        name,
                        offset,
                    } => {
                        members.push(Member {
                            name: std::mem::take(name),
                            offset: *offset,
                            value,
                        });
                        match self.peek() {
                            Some(b',') => {
                                self.pos += 1;
                                self.skip_ws();
                                (*name, *offset) = self.name()?;
                                break;
                            }
                            Some(b'}') => {
                                self.pos += 1;
                                let start = *start;
                                stack.pop();
                                value = Value::Object(split_off_exact(
                                    &mut members,
                                    start,
                                    stack.is_empty(),
                                ));
                            }
                            None => return self.error(self.pos, JsonErrorKind::UnexpectedEnd),
                            Some(_) => {
                                return self
                                    .error(self.pos, JsonErrorKind::ExpectedCommaOrEndOfObject);
                            }
                        }
                    }
                }
            }
        }
    }

    /// Steps over the bracket that opens an array or object, unless `depth`
    /// arrays and objects are open already and the limit is reached.
    fn open(&mut self, depth: usize) -> Result<(), JsonError> {
        // mutant-equivalent: (`>=` to `==` only) `depth` is the length of the stack, which
        // grows by one per successful `open`, so it reaches MAX_DEPTH before it could exceed it
        if depth >= MAX_DEPTH {
            return self.error(self.pos, JsonErrorKind::TooDeep);
        }
        self.pos += 1;
        Ok(())
    }

    /// `string name-separator` (section 4), the first two parts of a
    /// member, and the whitespace after them: the name and the offset of
    /// its opening quotation mark.
    fn name(&mut self) -> Result<(Cow<'a, str>, usize), JsonError> {
        let offset = self.pos;
        match self.peek() {
            Some(b'"') => {}
            None => return self.error(self.pos, JsonErrorKind::UnexpectedEnd),
            Some(_) => return self.error(self.pos, JsonErrorKind::ExpectedName),
        }
        let name = self.string()?;
        self.skip_ws();
        match self.peek() {
            Some(b':') => self.pos += 1,
            None => return self.error(self.pos, JsonErrorKind::UnexpectedEnd),
            Some(_) => return self.error(self.pos, JsonErrorKind::ExpectedColon),
        }
        self.skip_ws();
        Ok((name, offset))
    }

    /// `string` (section 7); the next byte is the opening quotation mark.
    /// A string without an escape is borrowed from the text; the first
    /// escape starts an owned copy, to which the unescaped runs between the
    /// escapes are appended whole.
    fn string(&mut self) -> Result<Cow<'a, str>, JsonError> {
        self.pos += 1;
        // Where the unescaped run begins that is not yet copied.
        let mut run = self.pos;
        let mut decoded: Option<String> = None;
        loop {
            match self.peek() {
                None => return self.error(self.pos, JsonErrorKind::UnexpectedEnd),
                Some(b'"') => {
                    let rest = self.slice(run, self.pos);
                    self.pos += 1;
                    return Ok(match decoded {
                        None => Cow::Borrowed(rest),
                        Some(mut decoded) => {
                            decoded.push_str(rest);
                            Cow::Owned(decoded)
                        }
                    });
                }
                Some(b'\\') => {
                    let decoded = decoded.get_or_insert_default();
                    decoded.push_str(self.slice(run, self.pos));
                    decoded.push(self.escape()?);
                    run = self.pos;
                }
                Some(0x00..=0x1F) => {
                    return self.error(self.pos, JsonErrorKind::ControlCharacter);
                }
                Some(_) => self.pos += 1,
            }
        }
    }

    /// `escape ( ... )` (section 7); the next byte is the reverse solidus.
    fn escape(&mut self) -> Result<char, JsonError> {
        let start = self.pos;
        self.pos += 1;
        let character = match self.peek() {
            None => return self.error(self.pos, JsonErrorKind::UnexpectedEnd),
            Some(b'"') => '"',
            Some(b'\\') => '\\',
            Some(b'/') => '/',
            Some(b'b') => '\u{8}',
            Some(b'f') => '\u{C}',
            Some(b'n') => '\n',
            Some(b'r') => '\r',
            Some(b't') => '\t',
            Some(b'u') => {
                self.pos += 1;
                return self.unicode_escape(start);
            }
            Some(_) => return self.error(start, JsonErrorKind::Escape),
        };
        self.pos += 1;
        Ok(character)
    }

    /// The rest of `%x75 4HEXDIG`; `start` is the offset of the reverse
    /// solidus, the next byte is the first digit.
    fn unicode_escape(&mut self, start: usize) -> Result<char, JsonError> {
        let Some(unit) = self.hex4() else {
            return self.error(start, JsonErrorKind::UnicodeEscape);
        };
        // Section 7: a character outside the Basic Multilingual Plane is
        // written as two escapes, its UTF-16 surrogate pair. UTF-16 (RFC
        // 2781, 2.2): the high surrogate carries the upper ten bits of the
        // scalar value less 0x10000, the low surrogate the lower ten.
        // mutant-equivalent: (`0xDBFF` to `56320` only) a unit 0xDC00 taken as a high surrogate
        // gives no pair or a scalar of at least 0x110000, both `UnpairedSurrogate` at `start`,
        // the error it gives as a lone low surrogate
        let scalar = if (0xD800..=0xDBFF).contains(&unit) {
            match self.low_surrogate() {
                Some(low) => 0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00),
                None => return self.error(start, JsonErrorKind::UnpairedSurrogate),
            }
        } else {
            unit
        };
        // What is left without a character is a low surrogate on its own.
        match char::from_u32(scalar) {
            Some(character) => Ok(character),
            None => self.error(start, JsonErrorKind::UnpairedSurrogate),
        }
    }

    /// The second escape of a surrogate pair, if one follows.
    fn low_surrogate(&mut self) -> Option<u32> {
        if self.bytes.get(self.pos..self.pos + 2) != Some(b"\\u") {
            return None;
        }
        self.pos += 2;
        let low = self.hex4()?;
        (0xDC00..=0xDFFF).contains(&low).then_some(low)
    }

    /// `4HEXDIG` as a number; `None`, with the position undefined, if one
    /// of the next four bytes is not a hexadecimal digit.
    fn hex4(&mut self) -> Option<u32> {
        let mut unit = 0;
        for _ in 0..4 {
            let digit = char::from(self.peek()?).to_digit(16)?;
            unit = unit * 16 + digit;
            self.pos += 1;
        }
        Some(unit)
    }

    /// `number` (section 6). The grammar decides where the token ends; the
    /// value is then converted by the standard library.
    fn number(&mut self) -> Result<Value<'a>, JsonError> {
        let start = self.pos;
        // [ minus ]
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        // int = zero / ( digit1-9 *DIGIT )
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => self.digits(),
            _ => return self.error(self.pos, JsonErrorKind::Number),
        }
        // frac = decimal-point 1*DIGIT
        if self.peek() == Some(b'.') {
            self.pos += 1;
            self.one_or_more_digits()?;
        }
        // exp = e [ minus / plus ] 1*DIGIT
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'-' | b'+')) {
                self.pos += 1;
            }
            self.one_or_more_digits()?;
        }
        let token = self.slice(start, self.pos);
        // The limits of section 6 (row RFC8259:6:18): an integer of the
        // text that fits i64 is exact; anything else is the nearest
        // binary64 value, which `str::parse` computes for every text of
        // this grammar, giving an infinity when the value is out of range.
        // A token with a fraction or an exponent holds `.`, `e` or `E`,
        // which no `i64` text holds, so it is never read as an integer.
        if let Ok(n) = token.parse::<i64>() {
            return Ok(Value::Number(Number::Int(n)));
        }
        match token.parse::<f64>() {
            Ok(x) if x.is_finite() => Ok(Value::Number(Number::Float(x))),
            _ => self.error(start, JsonErrorKind::NumberRange),
        }
    }

    /// `1*DIGIT`.
    fn one_or_more_digits(&mut self) -> Result<(), JsonError> {
        if !matches!(self.peek(), Some(b'0'..=b'9')) {
            return self.error(self.pos, JsonErrorKind::Number);
        }
        self.digits();
        Ok(())
    }

    /// `*DIGIT`.
    fn digits(&mut self) {
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
    }

    /// A literal name (section 3): exactly these bytes.
    fn literal(&mut self, name: &[u8], value: Value<'a>) -> Result<Value<'a>, JsonError> {
        let end = self.pos + name.len();
        if self.bytes.get(self.pos..end) != Some(name) {
            return self.error(self.pos, JsonErrorKind::Literal);
        }
        self.pos = end;
        Ok(value)
    }
}

/// The items of `shared` from `start` to the end, taken off it, in a
/// vector whose capacity is their number.
///
/// The outermost array or object (`outermost`; its items are then all that
/// `shared` holds) takes the shared vector itself and gives back its spare
/// room. A copy would have the outermost list, usually the longest of the
/// text, in memory twice at the end of the reading.
fn split_off_exact<T>(shared: &mut Vec<T>, start: usize, outermost: bool) -> Vec<T> {
    if outermost {
        let mut all = std::mem::take(shared);
        all.shrink_to_fit();
        all
    } else {
        // `Drain` knows its length, so the vector is allocated once, at
        // that size.
        shared.drain(start..).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;

    fn err(text: &[u8]) -> (JsonErrorKind, usize) {
        let error = parse(text).unwrap_err();
        (error.kind, error.offset)
    }

    /// The length and the capacity of every array and object in `value`,
    /// `value` first, then its elements or members in order, depth first.
    fn storage(value: &Value<'_>, out: &mut Vec<(usize, usize)>) {
        match value {
            Value::Array(elements) => {
                out.push((elements.len(), elements.capacity()));
                for element in elements {
                    storage(element, out);
                }
            }
            Value::Object(members) => {
                out.push((members.len(), members.capacity()));
                for member in members {
                    storage(&member.value, out);
                }
            }
            _ => {}
        }
    }

    fn storage_of(value: &Value<'_>) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        storage(value, &mut out);
        out
    }

    // spec: none - phase plan E0, 5.2, the budget of `json_parse_1mib`:
    // the peak of the live heap is at most six times the input, "tree of
    // small values over borrowed text". Room that a vector holds beyond its
    // elements is memory the tree does not use: a vector grown by doubling
    // holds up to twice what it needs, and one of five members holds eight.
    // Each array and object of a parsed text is therefore exactly as large
    // as its elements, at the top as well as inside; the lengths are
    // counted by hand from the texts.
    #[test]
    fn arrays_and_objects_hold_no_spare_room() {
        let value = parse(br#"[{"a":1,"b":2,"c":3,"d":4,"e":5},[1,null],[],{},[[[7]]]]"#).unwrap();
        assert_eq!(
            storage_of(&value),
            [
                (5, 5),
                (5, 5),
                (2, 2),
                (0, 0),
                (0, 0),
                (1, 1),
                (1, 1),
                (1, 1)
            ]
        );
        let value = parse(br#"{"x":[1,2,3],"y":{"z":true},"w":[]}"#).unwrap();
        assert_eq!(storage_of(&value), [(3, 3), (3, 3), (1, 1), (0, 0)]);
    }

    // spec: RFC8259:3:6
    // RFC 8259, section 3 "Values", L312: "null  = %x6e.75.6c.6c". The four
    // bytes are a value; one byte fewer is not, and one byte more is a
    // second token after the value.
    #[test]
    fn null_is_the_four_bytes_6e_75_6c_6c() {
        assert_eq!(parse(b"\x6e\x75\x6c\x6c"), Ok(Value::Null));
        assert_eq!(err(b"nul"), (JsonErrorKind::Literal, 0));
        assert_eq!(err(b"nulL"), (JsonErrorKind::Literal, 0));
    }

    // spec: RFC8259:3:7
    // RFC 8259, section 3 "Values", L314: "true  = %x74.72.75.65". One byte
    // replaced is not the literal.
    #[test]
    fn true_is_the_four_bytes_74_72_75_65() {
        assert_eq!(parse(b"\x74\x72\x75\x65"), Ok(Value::Bool(true)));
        assert_eq!(err(b"trua"), (JsonErrorKind::Literal, 0));
        assert_eq!(err(b"tru"), (JsonErrorKind::Literal, 0));
    }

    // spec: RFC8259:3:5
    // RFC 8259, section 3 "Values", L310: "false = %x66.61.6c.73.65". One
    // byte removed is not the literal.
    #[test]
    fn false_is_the_five_bytes_66_61_6c_73_65() {
        assert_eq!(parse(b"\x66\x61\x6c\x73\x65"), Ok(Value::Bool(false)));
        assert_eq!(err(b"fals"), (JsonErrorKind::Literal, 0));
        assert_eq!(err(b"falsy"), (JsonErrorKind::Literal, 0));
    }

    // spec: RFC8259:2:2 RFC8259:2:10
    // RFC 8259, section 2 "JSON Grammar", L257: "JSON-text = ws value ws";
    // L291: "%x20 / ; Space". Whitespace may stand on both sides of the one
    // value; a text without a value, and a text with anything else after the
    // value, are rejected at the byte where the grammar stops.
    #[test]
    fn a_text_is_one_value_between_optional_spaces() {
        assert_eq!(parse(b"null"), Ok(Value::Null));
        assert_eq!(parse(b" null"), Ok(Value::Null));
        assert_eq!(parse(b"null "), Ok(Value::Null));
        assert_eq!(parse(b"  true  "), Ok(Value::Bool(true)));
        assert_eq!(err(b""), (JsonErrorKind::UnexpectedEnd, 0));
        assert_eq!(err(b"   "), (JsonErrorKind::UnexpectedEnd, 3));
        assert_eq!(err(b"null null"), (JsonErrorKind::TrailingData, 5));
        assert_eq!(err(b"null  x"), (JsonErrorKind::TrailingData, 6));
        assert_eq!(err(b"nullx"), (JsonErrorKind::TrailingData, 4));
        assert_eq!(err(b" nul "), (JsonErrorKind::Literal, 1));
        assert_eq!(err(b" ?"), (JsonErrorKind::ExpectedValue, 1));
    }

    // spec: RFC8259:2:9 RFC8259:2:11 RFC8259:2:12 RFC8259:2:13
    // RFC 8259, section 2 "JSON Grammar", L287-L294: "Insignificant
    // whitespace is allowed before or after any of the six structural
    // characters", and ws is space, "%x09 / ; Horizontal tab", "%x0A / ;
    // Line feed or New line", "%x0D ) ; Carriage return". The list is closed:
    // form feed, vertical tab and U+00A0 are not whitespace (note of row
    // 2:13). Whitespace around each of the six structural characters is
    // tested with the arrays and objects below.
    #[test]
    fn whitespace_is_tab_line_feed_and_carriage_return_and_nothing_else() {
        assert_eq!(parse(b"\x09null"), Ok(Value::Null));
        assert_eq!(parse(b"null\x09"), Ok(Value::Null));
        assert_eq!(parse(b"\x0Anull"), Ok(Value::Null));
        assert_eq!(parse(b"null\x0A"), Ok(Value::Null));
        assert_eq!(parse(b"\x0Dnull"), Ok(Value::Null));
        assert_eq!(parse(b"null\x0D"), Ok(Value::Null));
        assert_eq!(parse(b"\r\n\t null \t\n\r"), Ok(Value::Null));
        assert_eq!(err(b"\x0Cnull"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(err(b"null\x0C"), (JsonErrorKind::TrailingData, 4));
        assert_eq!(err(b"\x0Bnull"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(err(b"null\x0B"), (JsonErrorKind::TrailingData, 4));
        assert_eq!(err(b"\x08null"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(err(b"\x0Enull"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(err(b"\x1Fnull"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(err(b"\x21null"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(
            err("\u{A0}null".as_bytes()),
            (JsonErrorKind::ExpectedValue, 0)
        );
        assert_eq!(
            err("null\u{A0}".as_bytes()),
            (JsonErrorKind::TrailingData, 4)
        );
    }

    // spec: RFC8259:3:2
    // RFC 8259, section 3 "Values", L305: "The literal names MUST be
    // lowercase." Each name with one or all letters in upper case is
    // rejected (note of the row).
    #[test]
    fn literal_names_in_upper_case_are_rejected() {
        assert_eq!(err(b"Null"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(err(b"NULL"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(err(b"nuLl"), (JsonErrorKind::Literal, 0));
        assert_eq!(err(b"True"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(err(b"TRUE"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(err(b"truE"), (JsonErrorKind::Literal, 0));
        assert_eq!(err(b"False"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(err(b"FALSE"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(err(b"fAlse"), (JsonErrorKind::Literal, 0));
    }

    // spec: RFC8259:3:3 RFC8259:6:7
    // RFC 8259, section 3 "Values", L305: "No other literal names are
    // allowed."; section 6 "Numbers", L377-L378: "Numeric values that cannot be
    // represented in the grammar below (such as Infinity and NaN) are not
    // permitted." Reader side; the writer side of 6:7 is in the writer.
    #[test]
    fn other_literal_names_are_rejected() {
        assert_eq!(err(b"NaN"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(err(b"nan"), (JsonErrorKind::Literal, 0));
        assert_eq!(err(b"Infinity"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(err(b"infinity"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(err(b"undefined"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(err(b"nil"), (JsonErrorKind::Literal, 0));
        assert_eq!(err(b"none"), (JsonErrorKind::Literal, 0));
        assert_eq!(err(b"yes"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(err(b"t"), (JsonErrorKind::Literal, 0));
        assert_eq!(err(b"f"), (JsonErrorKind::Literal, 0));
    }

    fn int(text: &str) -> i64 {
        match parse(text.as_bytes()) {
            Ok(Value::Number(Number::Int(n))) => n,
            other => panic!("{text}: not an integer: {other:?}"),
        }
    }

    // spec: RFC8259:6:10 RFC8259:6:14 RFC8259:6:17
    // RFC 8259, section 6 "Numbers", L399: "int = zero / ( digit1-9 *DIGIT
    // )"; L384: "digit1-9 = %x31-39"; L405: "zero = %x30". Both alternatives
    // of int, the two ends of digit1-9, and the bytes on either side of the
    // digits, which begin no number.
    #[test]
    fn an_integer_is_zero_or_a_nonzero_digit_followed_by_digits() {
        assert_eq!(int("\x30"), 0);
        assert_eq!(int("\x31"), 1);
        assert_eq!(int("\x39"), 9);
        assert_eq!(int("5"), 5);
        assert_eq!(int("10"), 10);
        assert_eq!(int("1234567890"), 1_234_567_890);
        assert_eq!(int("9081726354"), 9_081_726_354);
        assert_eq!(int(" 42 "), 42);
        assert_eq!(err(b"\x2F"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(err(b"\x3A"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(err(b"4\x3A"), (JsonErrorKind::TrailingData, 1));
        assert_eq!(err(b"4\x2F"), (JsonErrorKind::TrailingData, 1));
        assert_eq!(err(b"1 2"), (JsonErrorKind::TrailingData, 2));
    }

    // spec: RFC8259:6:2 RFC8259:6:15
    // RFC 8259, section 6 "Numbers", L366-L367: "an integer component that
    // may be prefixed with an optional minus sign"; L401: "minus = %x2D".
    // One minus sign, directly before the digits; a plus sign is not in the
    // grammar of int (note of row 6:2).
    #[test]
    fn an_integer_may_have_one_minus_sign_and_no_plus_sign() {
        assert_eq!(int("\x2D1"), -1);
        assert_eq!(int("-0"), 0);
        assert_eq!(int("-120"), -120);
        assert_eq!(err(b"-"), (JsonErrorKind::Number, 1));
        assert_eq!(err(b"--1"), (JsonErrorKind::Number, 1));
        assert_eq!(err(b"- 1"), (JsonErrorKind::Number, 1));
        assert_eq!(err(b"-x"), (JsonErrorKind::Number, 1));
        assert_eq!(err(b"1-"), (JsonErrorKind::TrailingData, 1));
        assert_eq!(err(b"+1"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(err(b"+0"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(err(b"-+1"), (JsonErrorKind::Number, 1));
    }

    // spec: RFC8259:6:3
    // RFC 8259, section 6 "Numbers", L368: "Leading zeros are not allowed."
    // The number ends after its zero, so the digit that follows is a second
    // token; 0 and -0 themselves are numbers (note of the row).
    #[test]
    fn leading_zeros_are_rejected() {
        assert_eq!(int("0"), 0);
        assert_eq!(int("-0"), 0);
        assert_eq!(err(b"01"), (JsonErrorKind::TrailingData, 1));
        assert_eq!(err(b"-01"), (JsonErrorKind::TrailingData, 2));
        assert_eq!(err(b"00"), (JsonErrorKind::TrailingData, 1));
        assert_eq!(err(b"007"), (JsonErrorKind::TrailingData, 1));
        assert_eq!(err(b"-00"), (JsonErrorKind::TrailingData, 2));
    }

    fn float(text: &str) -> f64 {
        match parse(text.as_bytes()) {
            Ok(Value::Number(Number::Float(x))) => x,
            other => panic!("{text}: not a non-integer number: {other:?}"),
        }
    }

    // spec: RFC8259:6:4 RFC8259:6:9 RFC8259:6:13
    // RFC 8259, section 6 "Numbers", L371: "A fraction part is a decimal
    // point followed by one or more digits."; L382: "decimal-point = %x2E";
    // L390: "frac = decimal-point 1*DIGIT". The values are exact in binary64
    // (halves, quarters and eighths), so the expected values are exact.
    #[test]
    fn a_fraction_is_a_point_followed_by_at_least_one_digit() {
        assert_eq!(float("1\x2E5"), 1.5);
        assert_eq!(float("0.25"), 0.25);
        assert_eq!(float("-0.5"), -0.5);
        assert_eq!(float("12.125"), 12.125);
        assert_eq!(float("3.0"), 3.0);
        assert_eq!(float("0.000"), 0.0);
        assert_eq!(err(b"1."), (JsonErrorKind::Number, 2));
        assert_eq!(err(b"1.x"), (JsonErrorKind::Number, 2));
        assert_eq!(err(b"1. 5"), (JsonErrorKind::Number, 2));
        assert_eq!(err(b"1..5"), (JsonErrorKind::Number, 2));
        assert_eq!(err(b".5"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(err(b"-.5"), (JsonErrorKind::Number, 1));
        assert_eq!(err(b"1,5"), (JsonErrorKind::TrailingData, 1));
        assert_eq!(err(b"1.5.5"), (JsonErrorKind::TrailingData, 3));
    }

    // spec: RFC8259:6:5 RFC8259:6:6 RFC8259:6:11 RFC8259:6:12 RFC8259:6:16
    // RFC 8259, section 6 "Numbers", L373-L375: "An exponent part begins
    // with the letter E in uppercase or lowercase, which may be followed by a
    // plus or minus sign. The E and optional sign are followed by one or more
    // digits."; L386: "e = %x65 / %x45"; L388: "exp = e [ minus / plus ]
    // 1*DIGIT"; L403: "plus = %x2B". Expected values are exact in binary64.
    #[test]
    fn an_exponent_is_e_an_optional_sign_and_at_least_one_digit() {
        assert_eq!(float("1\x652"), 100.0);
        assert_eq!(float("1\x452"), 100.0);
        assert_eq!(float("1e\x2B2"), 100.0);
        assert_eq!(float("1E+2"), 100.0);
        assert_eq!(float("5e\x2D1"), 0.5);
        assert_eq!(float("5E-1"), 0.5);
        assert_eq!(float("1e02"), 100.0);
        assert_eq!(float("0e0"), 0.0);
        assert_eq!(float("-2e3"), -2000.0);
        assert_eq!(float("1.5e3"), 1500.0);
        assert_eq!(err(b"1e"), (JsonErrorKind::Number, 2));
        assert_eq!(err(b"1E"), (JsonErrorKind::Number, 2));
        assert_eq!(err(b"1e+"), (JsonErrorKind::Number, 3));
        assert_eq!(err(b"1e-"), (JsonErrorKind::Number, 3));
        assert_eq!(err(b"1e+-2"), (JsonErrorKind::Number, 3));
        assert_eq!(err(b"1e++2"), (JsonErrorKind::Number, 3));
        assert_eq!(err(b"1e 2"), (JsonErrorKind::Number, 2));
        assert_eq!(err(b"1ex"), (JsonErrorKind::Number, 2));
        assert_eq!(err(b"1d2"), (JsonErrorKind::TrailingData, 1));
        assert_eq!(err(b"1f2"), (JsonErrorKind::TrailingData, 1));
        assert_eq!(err(b"1e2e3"), (JsonErrorKind::TrailingData, 3));
        assert_eq!(err(b"e2"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(err(b"-e2"), (JsonErrorKind::Number, 1));
    }

    // spec: RFC8259:6:18 RFC8259:9:5
    // RFC 8259, section 6 "Numbers", L407: "This specification allows
    // implementations to set limits on the range and precision of numbers
    // accepted."; section 9 "Parsers", L549: "An implementation may set
    // limits on the range and precision of numbers." Our limit, from the note
    // of row 6:18: a number written as an integer that fits i64 is kept
    // exactly; every other number must have a finite nearest binary64 value,
    // otherwise a typed error at the first byte of the number.
    // 2^63 = 9223372036854775808 and 2^64 = 18446744073709551616 are exact
    // in binary64.
    #[test]
    fn integers_within_i64_are_exact_and_other_numbers_must_be_finite_binary64() {
        assert_eq!(int("9223372036854775807"), i64::MAX);
        assert_eq!(int("-9223372036854775808"), i64::MIN);
        assert_eq!(float("9223372036854775808"), 9_223_372_036_854_775_808.0);
        assert_eq!(float("-9223372036854775809"), -9_223_372_036_854_775_808.0);
        assert_eq!(float("18446744073709551616"), 18_446_744_073_709_551_616.0);
        // The largest finite binary64 value, (2 - 2^-52) * 2^1023.
        assert_eq!(
            float("1.7976931348623157e308").to_bits(),
            0x7FEF_FFFF_FFFF_FFFF
        );
        assert_eq!(err(b"1e309"), (JsonErrorKind::NumberRange, 0));
        assert_eq!(err(b" -1e309"), (JsonErrorKind::NumberRange, 1));
        let mut huge = String::from("1");
        huge.push_str(&"0".repeat(400));
        assert_eq!(err(huge.as_bytes()), (JsonErrorKind::NumberRange, 0));
        // Too small for binary64: the nearest value is zero, which is finite.
        assert_eq!(float("1e-400"), 0.0);
    }

    // spec: RFC8259:6:21
    // RFC 8259, section 6 "Numbers", L413-L414: "A JSON number such as 1E400
    // or 3.141592653589793238462643383279 may indicate potential
    // interoperability problems". Note of the row: 1E400 is a typed range
    // error; the long fraction is accepted and rounds to the nearest
    // binary64, which is the double nearest to pi, 0x400921FB54442D18.
    #[test]
    fn the_two_numbers_of_section_6_are_a_range_error_and_a_rounded_value() {
        assert_eq!(err(b"1E400"), (JsonErrorKind::NumberRange, 0));
        assert_eq!(
            float("3.141592653589793238462643383279").to_bits(),
            0x4009_21FB_5444_2D18
        );
    }

    // spec: RFC8259:6:1 RFC8259:6:8
    // RFC 8259, section 6 "Numbers", L365: "A number is represented in base
    // 10 using decimal digits."; L380: "number = [ minus ] int [ frac ] [ exp
    // ]". All four parts in their one order; hexadecimal, octal and binary
    // forms, digit separators and digits of other scripts are rejected (note
    // of row 6:1).
    #[test]
    fn a_number_is_decimal_with_its_parts_in_one_order() {
        assert_eq!(float("-12.5e-1"), -1.25);
        assert_eq!(float("12.5E+1"), 125.0);
        // The digit 9 opens a fraction and an exponent as any other does.
        assert_eq!(float("0.9"), 0.9);
        assert_eq!(float("1e9"), 1e9);
        assert_eq!(err(b"1e2.5"), (JsonErrorKind::TrailingData, 3));
        assert_eq!(err(b"1-2"), (JsonErrorKind::TrailingData, 1));
        assert_eq!(err(b"1.-2"), (JsonErrorKind::Number, 2));
        assert_eq!(err(b"0x10"), (JsonErrorKind::TrailingData, 1));
        assert_eq!(err(b"0X1F"), (JsonErrorKind::TrailingData, 1));
        assert_eq!(err(b"0o17"), (JsonErrorKind::TrailingData, 1));
        assert_eq!(err(b"0b11"), (JsonErrorKind::TrailingData, 1));
        assert_eq!(err(b"1_000"), (JsonErrorKind::TrailingData, 1));
        assert_eq!(err(b"1A"), (JsonErrorKind::TrailingData, 1));
        assert_eq!(err(b"0.1F"), (JsonErrorKind::TrailingData, 3));
        assert_eq!(err(b"A"), (JsonErrorKind::ExpectedValue, 0));
        // U+0663 ARABIC-INDIC DIGIT THREE is a digit, and not a decimal digit
        // of this grammar.
        assert_eq!(err("\u{663}".as_bytes()), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(err("1\u{663}".as_bytes()), (JsonErrorKind::TrailingData, 1));
    }

    fn string(text: &str) -> String {
        match parse(text.as_bytes()) {
            Ok(Value::String(s)) => s.into_owned(),
            other => panic!("{text}: not a string: {other:?}"),
        }
    }

    // spec: RFC8259:7:1 RFC8259:7:7 RFC8259:7:18
    // RFC 8259, section 7 "Strings", L427: "A string begins and ends with
    // quotation marks."; L461: "string = quotation-mark *char
    // quotation-mark"; L477: "quotation-mark = %x22". Zero characters and
    // some; either quotation mark missing; another quoting character.
    #[test]
    fn a_string_stands_between_two_quotation_marks() {
        assert_eq!(string("\x22\x22"), "");
        assert_eq!(string("\"a\""), "a");
        assert_eq!(string("\"Hello world!\""), "Hello world!");
        assert_eq!(string(" \"a b\" "), "a b");
        assert_eq!(err(b"\""), (JsonErrorKind::UnexpectedEnd, 1));
        assert_eq!(err(b"\"abc"), (JsonErrorKind::UnexpectedEnd, 4));
        assert_eq!(err(b"abc\""), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(err(b"\"a\"\""), (JsonErrorKind::TrailingData, 3));
        assert_eq!(err(b"'a'"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(err(b"`a`"), (JsonErrorKind::ExpectedValue, 0));
    }

    // spec: RFC8259:8.1:1
    // RFC 8259, section 8.1 "Character Encoding", L485-L486: "JSON text
    // exchanged between systems that are not part of a closed ecosystem MUST
    // be encoded using UTF-8 [RFC3629]." Accepted: sequences of one to four
    // bytes. Rejected, with the offset of the first bad byte (note of the
    // row): a lone continuation byte, a truncated sequence, an overlong
    // form, an encoded surrogate, a value above U+10FFFF, Latin-1 and UTF-16
    // text. The writer side is in the writer.
    #[test]
    fn a_text_must_be_utf8() {
        assert_eq!(
            string("\"\u{7F}\u{80}\u{7FF}\u{800}\u{FFFF}\u{10000}\u{10FFFF}\""),
            "\u{7F}\u{80}\u{7FF}\u{800}\u{FFFF}\u{10000}\u{10FFFF}"
        );
        assert_eq!(parse(b"\"\xC3\xA9\""), Ok(Value::String("\u{E9}".into())));
        assert_eq!(err(b"\"\x80\""), (JsonErrorKind::InvalidUtf8, 1));
        assert_eq!(err(b"\"a\xC3\""), (JsonErrorKind::InvalidUtf8, 2));
        assert_eq!(err(b"\"\xE2\x82\""), (JsonErrorKind::InvalidUtf8, 1));
        assert_eq!(err(b"\"\xC0\xAF\""), (JsonErrorKind::InvalidUtf8, 1));
        assert_eq!(err(b"\"\xED\xA0\x80\""), (JsonErrorKind::InvalidUtf8, 1));
        assert_eq!(
            err(b"\"\xF4\x90\x80\x80\""),
            (JsonErrorKind::InvalidUtf8, 1)
        );
        assert_eq!(err(b"\"\xFF\""), (JsonErrorKind::InvalidUtf8, 1));
        // "é" in ISO 8859-1.
        assert_eq!(err(b"\"\xE9\""), (JsonErrorKind::InvalidUtf8, 1));
        // Outside a string, and after the value.
        assert_eq!(err(b"\xFFnull"), (JsonErrorKind::InvalidUtf8, 0));
        assert_eq!(err(b"null \xC3"), (JsonErrorKind::InvalidUtf8, 5));
        // "1" in UTF-16 with a byte order mark, little and big endian.
        assert_eq!(err(b"\xFF\xFE1\x00"), (JsonErrorKind::InvalidUtf8, 0));
        assert_eq!(err(b"\xFE\xFF\x001"), (JsonErrorKind::InvalidUtf8, 0));
    }

    // spec: RFC8259:8.1:3
    // RFC 8259, section 8.1 "Character Encoding", L496-L498: "implementations
    // that parse JSON texts MAY ignore the presence of a byte order mark
    // rather than treating it as an error." Decision in the note of the row:
    // the permission is not used; a text that begins with U+FEFF (EF BB BF)
    // is rejected with an error of its own. Inside a string U+FEFF is a
    // character like any other.
    #[test]
    fn a_byte_order_mark_is_an_error() {
        assert_eq!(err(b"\xEF\xBB\xBFnull"), (JsonErrorKind::ByteOrderMark, 0));
        assert_eq!(err(b"\xEF\xBB\xBF"), (JsonErrorKind::ByteOrderMark, 0));
        assert_eq!(err(b" \xEF\xBB\xBFnull"), (JsonErrorKind::ExpectedValue, 1));
        assert_eq!(err(b"null\xEF\xBB\xBF"), (JsonErrorKind::TrailingData, 4));
        assert_eq!(string("\"\u{FEFF}\""), "\u{FEFF}");
    }

    // spec: RFC8259:7:2 RFC8259:7:25
    // RFC 8259, section 7 "Strings", L428-L431: "All Unicode characters may
    // be placed within the quotation marks, except for the characters that
    // MUST be escaped: quotation mark, reverse solidus, and the control
    // characters (U+0000 through U+001F)." Reader side: each of the 32
    // control characters, raw, is rejected where it stands; a raw quotation
    // mark ends the string; a raw reverse solidus begins an escape. The
    // writer side is in the writer.
    #[test]
    fn raw_control_characters_in_a_string_are_rejected() {
        for byte in 0x00..=0x1Fu8 {
            let text = [b'"', b'a', byte, b'"'];
            assert_eq!(
                err(&text),
                (JsonErrorKind::ControlCharacter, 2),
                "{byte:#x}"
            );
        }
        assert_eq!(err(b"\"\n\""), (JsonErrorKind::ControlCharacter, 1));
        assert_eq!(err(b"\"a\"b\""), (JsonErrorKind::TrailingData, 3));
        assert_eq!(err(b"\"\\\""), (JsonErrorKind::UnexpectedEnd, 3));
    }

    // spec: RFC8259:7:19
    // RFC 8259, section 7 "Strings", L479: "unescaped = %x20-21 / %x23-5B /
    // %x5D-10FFFF". The ends of the three ranges are characters of a string
    // as they stand; the bytes just outside are not: 1F is a control
    // character, 22 ends the string, 5C begins an escape.
    #[test]
    fn unescaped_characters_are_the_three_ranges_of_the_grammar() {
        assert_eq!(string("\"\x20\""), "\x20");
        assert_eq!(string("\"\x21\""), "\x21");
        assert_eq!(string("\"\x23\""), "\x23");
        assert_eq!(string("\"\x5B\""), "\x5B");
        assert_eq!(string("\"\x5D\""), "\x5D");
        assert_eq!(string("\"\x7F\""), "\x7F");
        assert_eq!(string("\"\u{2028}\u{2029}\""), "\u{2028}\u{2029}");
        assert_eq!(string("\"\u{10FFFF}\""), "\u{10FFFF}");
        assert_eq!(err(b"\"\x1F\""), (JsonErrorKind::ControlCharacter, 1));
        assert_eq!(err(b"\"\x22\""), (JsonErrorKind::TrailingData, 2));
        assert_eq!(err(b"\"\x5C\""), (JsonErrorKind::UnexpectedEnd, 3));
    }

    // spec: RFC8259:7:8 RFC8259:7:9 RFC8259:7:10 RFC8259:7:11 RFC8259:7:12 RFC8259:7:13 RFC8259:7:14 RFC8259:7:15 RFC8259:7:17 RFC8259:7:22
    // RFC 8259, section 7 "Strings", L442: "Alternatively, there are
    // two-character sequence escape representations of some popular
    // characters."; L465-L472, one line of the grammar per escape: %x22 is
    // U+0022, %x5C is U+005C, %x2F is U+002F, %x62 is U+0008, %x66 is U+000C,
    // %x6E is U+000A, %x72 is U+000D, %x74 is U+0009; L475: "escape = %x5C".
    // Each decodes to its character and to nothing else, also next to
    // unescaped text and to another escape.
    #[test]
    fn each_two_character_escape_decodes_to_its_character() {
        assert_eq!(string("\"\x5C\x22\""), "\u{22}");
        assert_eq!(string("\"\x5C\x5C\""), "\u{5C}");
        assert_eq!(string("\"\x5C\x2F\""), "\u{2F}");
        assert_eq!(string("\"\x5C\x62\""), "\u{08}");
        assert_eq!(string("\"\x5C\x66\""), "\u{0C}");
        assert_eq!(string("\"\x5C\x6E\""), "\u{0A}");
        assert_eq!(string("\"\x5C\x72\""), "\u{0D}");
        assert_eq!(string("\"\x5C\x74\""), "\u{09}");
        assert_eq!(string(r#""a\nb""#), "a\nb");
        assert_eq!(string(r#""ab\n""#), "ab\n");
        assert_eq!(string(r#""\nab""#), "\nab");
        assert_eq!(string(r#""\t\"\\\/x\b\f\n\r""#), "\t\"\\/x\u{8}\u{C}\n\r");
        assert_eq!(string(r#""é\tü""#), "é\tü");
        // A solidus needs no escape.
        assert_eq!(string("\"/\""), "/");
        assert_eq!(err(b"\"\\"), (JsonErrorKind::UnexpectedEnd, 2));
        assert_eq!(err(b"\"a\\n"), (JsonErrorKind::UnexpectedEnd, 4));
    }

    // spec: RFC8259:7:4 RFC8259:7:16 RFC8259:7:26
    // RFC 8259, section 7 "Strings", L433-L434: "If the character is in the
    // Basic Multilingual Plane (U+0000 through U+FFFF)", then (the first
    // six assertions, with both ends of the plane, are read as that
    // character) L434-L437: "it may be represented as a
    // six-character sequence: a reverse solidus, followed by the lowercase
    // letter u, followed by four hexadecimal digits that encode the
    // character's code point"; L473: "%x75 4HEXDIG ) ; uXXXX U+XXXX". This
    // is the last alternative: every other letter after a reverse solidus is
    // rejected (note of row 7:16), and so are an uppercase U and fewer than
    // four digits (note of row 7:4).
    #[test]
    fn a_u_escape_has_exactly_four_hexadecimal_digits() {
        assert_eq!(string(r#""\u0041""#), "A");
        assert_eq!(string(r#""\u00e9""#), "\u{E9}");
        assert_eq!(string(r#""\u20ac""#), "\u{20AC}");
        assert_eq!(string(r#""\u0000""#), "\u{0}");
        assert_eq!(string(r#""\uffff""#), "\u{FFFF}");
        assert_eq!(string(r#""\u1234""#), "\u{1234}");
        assert_eq!(string(r#""\u00411""#), "A1");
        assert_eq!(string(r#""x\u0041y\u0042""#), "xAyB");
        assert_eq!(err(br#""\U0041""#), (JsonErrorKind::Escape, 1));
        assert_eq!(err(br#""\u041""#), (JsonErrorKind::UnicodeEscape, 1));
        assert_eq!(err(br#""a\u41""#), (JsonErrorKind::UnicodeEscape, 2));
        assert_eq!(err(br#""\u""#), (JsonErrorKind::UnicodeEscape, 1));
        assert_eq!(err(br#""\u004"#), (JsonErrorKind::UnicodeEscape, 1));
        assert_eq!(err(br#""\u004g""#), (JsonErrorKind::UnicodeEscape, 1));
        assert_eq!(err(br#""\u 041""#), (JsonErrorKind::UnicodeEscape, 1));
        assert_eq!(err(br#""\u+041""#), (JsonErrorKind::UnicodeEscape, 1));
        assert_eq!(err(br#""\u{41}""#), (JsonErrorKind::UnicodeEscape, 1));
        // The neighbours of the hexadecimal digits in ASCII: / : @ G ` g.
        for other in *b"/:@G`g" {
            let text = [b'"', b'\\', b'u', b'0', b'0', b'4', other, b'"'];
            assert_eq!(err(&text), (JsonErrorKind::UnicodeEscape, 1), "{other:#x}");
        }
        for letter in [
            "a", "c", "d", "e", "g", "v", "x", "0", "'", " ", "B", "F", "N", "R", "T", "é",
        ] {
            let text = format!("\"ab\\{letter}\"");
            assert_eq!(err(text.as_bytes()), (JsonErrorKind::Escape, 3), "{letter}");
        }
        assert_eq!(err(b"\"\\\n\""), (JsonErrorKind::Escape, 1));
    }

    // spec: RFC8259:7:5
    // RFC 8259, section 7 "Strings", L437-L438: "The hexadecimal letters A
    // through F can be uppercase or lowercase." Each of the six letters in
    // both cases, and mixed.
    #[test]
    fn hexadecimal_letters_in_a_u_escape_may_be_of_either_case() {
        assert_eq!(string(r#""\u00AA\u00aa""#), "\u{AA}\u{AA}");
        assert_eq!(string(r#""\u00BB\u00bb""#), "\u{BB}\u{BB}");
        assert_eq!(string(r#""\u00CC\u00cc""#), "\u{CC}\u{CC}");
        assert_eq!(string(r#""\u00DD\u00dd""#), "\u{DD}\u{DD}");
        assert_eq!(string(r#""\u00EE\u00ee""#), "\u{EE}\u{EE}");
        assert_eq!(string(r#""\u00FF\u00ff""#), "\u{FF}\u{FF}");
        assert_eq!(string(r#""\uAbCd\uaBcD""#), "\u{ABCD}\u{ABCD}");
    }

    // spec: RFC8259:7:3
    // RFC 8259, section 7 "Strings", L433: "Any character may be escaped."
    // Characters that need no escape, written as escapes, are the same
    // characters: a letter, a digit, a space, the solidus, U+007F, a
    // character of the last BMP row; and so are the three that need one.
    #[test]
    fn any_character_may_be_escaped() {
        assert_eq!(string(r#""\u0061""#), "a");
        assert_eq!(string(r#""\u0061""#), string("\"a\""));
        assert_eq!(
            string(r#""\u0037\u0020\u002F\u007F\uFFFD""#),
            "7 /\u{7F}\u{FFFD}"
        );
        assert_eq!(string(r#""\u0022\u005C\u000A""#), "\"\\\n");
    }

    // spec: RFC8259:7:21 RFC8259:7:23
    // RFC 8259, section 7 "Strings", L438-L440: "a string containing only a
    // single reverse solidus character may be represented as" the six
    // characters quotation mark, reverse solidus, u005C, quotation mark;
    // L443-L445: "may be represented more compactly as "\\"". Both texts are
    // the one-character string U+005C, and the two results are equal.
    #[test]
    fn the_two_printed_forms_of_a_reverse_solidus_are_one_character() {
        assert_eq!(parse(br#""\u005C""#), Ok(Value::String("\u{5C}".into())));
        assert_eq!(parse(br#""\\""#), Ok(Value::String("\u{5C}".into())));
        assert_eq!(string(r#""\u005C""#).chars().count(), 1);
        assert_eq!(parse(br#""\u005C""#), parse(br#""\\""#));
    }

    // spec: RFC8259:7:6 RFC8259:7:24
    // RFC 8259, section 7 "Strings", L455-L459: "To escape an extended
    // character that is not in the Basic Multilingual Plane, the character is
    // represented as a 12-character sequence, encoding the UTF-16 surrogate
    // pair. So, for example, a string containing only the G clef character
    // (U+1D11E) may be represented as" the escapes uD834 uDD1E. The pair is
    // one scalar value, UTF-8 F0 9D 84 9E (note of row 7:24). The four
    // corners of the surrogate ranges: D800 DC00 is U+10000, DBFF DFFF is
    // U+10FFFF, D800 DFFF is U+103FF, DBFF DC00 is U+10FC00 (UTF-16: 0x10000
    // + (high - 0xD800) * 0x400 + (low - 0xDC00)).
    #[test]
    fn a_surrogate_pair_of_u_escapes_is_one_character() {
        assert_eq!(string(r#""\uD834\uDD1E""#), "\u{1D11E}");
        assert_eq!(
            string(r#""\uD834\uDD1E""#).as_bytes(),
            [0xF0, 0x9D, 0x84, 0x9E]
        );
        assert_eq!(string(r#""\uD834\uDD1E""#).chars().count(), 1);
        assert_eq!(string(r#""\ud834\udd1e""#), "\u{1D11E}");
        assert_eq!(string(r#""\uD800\uDC00""#), "\u{10000}");
        assert_eq!(string(r#""\uDBFF\uDFFF""#), "\u{10FFFF}");
        assert_eq!(string(r#""\uD800\uDFFF""#), "\u{103FF}");
        assert_eq!(string(r#""\uDBFF\uDC00""#), "\u{10FC00}");
        assert_eq!(string(r#""a\uD83D\uDE00b""#), "a\u{1F600}b");
        // The neighbours of the surrogates are characters of their own.
        assert_eq!(string(r#""\uD7FF\uE000""#), "\u{D7FF}\u{E000}");
    }

    // spec: RFC8259:8.2:1 RFC8259:9:6
    // RFC 8259, section 8.2 "Unicode Characters", L519-L522: "the ABNF in
    // this specification allows member names and string values to contain
    // bit sequences that cannot encode Unicode characters; for example," the
    // escape uDEAD, "a single unpaired UTF-16 surrogate"; section 9
    // "Parsers", L550-L551: "An implementation may set limits on the length
    // and character contents of strings." Our limit, from the notes of the
    // two rows: a string is a sequence of Unicode scalar values, and an
    // escape for a surrogate that is not half of a pair is a typed error at
    // its reverse solidus. The writer cannot produce one: see the writer.
    #[test]
    fn an_unpaired_surrogate_escape_is_an_error() {
        assert_eq!(err(br#""\uDEAD""#), (JsonErrorKind::UnpairedSurrogate, 1));
        assert_eq!(err(br#""ab\uDC00""#), (JsonErrorKind::UnpairedSurrogate, 3));
        assert_eq!(err(br#""\uDFFF""#), (JsonErrorKind::UnpairedSurrogate, 1));
        assert_eq!(err(br#""\uD800""#), (JsonErrorKind::UnpairedSurrogate, 1));
        assert_eq!(err(br#""\uDBFF""#), (JsonErrorKind::UnpairedSurrogate, 1));
        assert_eq!(err(br#""\uD834x""#), (JsonErrorKind::UnpairedSurrogate, 1));
        assert_eq!(err(br#""\uD834\n""#), (JsonErrorKind::UnpairedSurrogate, 1));
        assert_eq!(
            err(br#""\uD834\u0041""#),
            (JsonErrorKind::UnpairedSurrogate, 1)
        );
        assert_eq!(
            err(br#""\uD834\uDBFF""#),
            (JsonErrorKind::UnpairedSurrogate, 1)
        );
        assert_eq!(
            err(br#""\uD834\uE000""#),
            (JsonErrorKind::UnpairedSurrogate, 1)
        );
        assert_eq!(
            err(br#""\uD834\uD834\uDD1E""#),
            (JsonErrorKind::UnpairedSurrogate, 1)
        );
        assert_eq!(
            err(br#""\uDD1E\uD834""#),
            (JsonErrorKind::UnpairedSurrogate, 1)
        );
        assert_eq!(
            err(br#""\uD834\uDD1""#),
            (JsonErrorKind::UnpairedSurrogate, 1)
        );
        assert_eq!(err(br#""\uD834"#), (JsonErrorKind::UnpairedSurrogate, 1));
        assert_eq!(err(br#""\uD834\"#), (JsonErrorKind::UnpairedSurrogate, 1));
        // As a member name.
        assert_eq!(
            err(br#"{"\uDEAD":1}"#),
            (JsonErrorKind::UnpairedSurrogate, 2)
        );
    }

    fn array(text: &str) -> Vec<Value<'_>> {
        match parse(text.as_bytes()) {
            Ok(Value::Array(elements)) => elements,
            other => panic!("{text}: not an array: {other:?}"),
        }
    }

    // spec: RFC8259:2:3 RFC8259:2:5 RFC8259:5:3
    // RFC 8259, section 5 "Arrays", L357: "array = begin-array [ value *(
    // value-separator value ) ] end-array"; section 2, L261: "begin-array =
    // ws %x5B ws"; L265: "end-array = ws %x5D ws". This test is the option
    // left out: the empty array (note of row 5:3), with whitespace on either
    // side of each bracket, and each bracket missing or replaced.
    #[test]
    fn an_empty_array_is_two_square_brackets() {
        assert_eq!(parse(b"\x5B\x5D"), Ok(Value::Array(vec![])));
        assert_eq!(parse(b" [ ] "), Ok(Value::Array(vec![])));
        assert_eq!(parse(b"\t[\n\r]\n"), Ok(Value::Array(vec![])));
        assert_eq!(err(b"["), (JsonErrorKind::UnexpectedEnd, 1));
        assert_eq!(err(b"[ "), (JsonErrorKind::UnexpectedEnd, 2));
        assert_eq!(err(b"]"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(err(b"[)"), (JsonErrorKind::ExpectedValue, 1));
        assert_eq!(err(b"(]"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(err(b"[}"), (JsonErrorKind::ExpectedValue, 1));
        assert_eq!(err(b"[]]"), (JsonErrorKind::TrailingData, 2));
    }

    // spec: RFC8259:2:8 RFC8259:5:1 RFC8259:5:2 RFC8259:5:3
    // RFC 8259, section 5 "Arrays", L354-L355: "An array structure is
    // represented as square brackets surrounding zero or more values (or
    // elements). Elements are separated by commas."; L357 (the array
    // production); section 2, L271: "value-separator = ws %x2C ws". One
    // element, several, whitespace on either side of the comma; a comma
    // missing, doubled, leading, trailing or replaced.
    #[test]
    fn array_elements_are_separated_by_single_commas() {
        assert_eq!(array("[null]"), [Value::Null]);
        assert_eq!(array("[ null ]"), [Value::Null]);
        assert_eq!(
            array("[true\x2Cfalse]"),
            [Value::Bool(true), Value::Bool(false)]
        );
        assert_eq!(
            array("[true , false\n,\tnull]"),
            [Value::Bool(true), Value::Bool(false), Value::Null]
        );
        assert_eq!(err(b"[null"), (JsonErrorKind::UnexpectedEnd, 5));
        assert_eq!(err(b"[null "), (JsonErrorKind::UnexpectedEnd, 6));
        assert_eq!(err(b"[null,"), (JsonErrorKind::UnexpectedEnd, 6));
        assert_eq!(
            err(b"[true false]"),
            (JsonErrorKind::ExpectedCommaOrEndOfArray, 6)
        );
        assert_eq!(
            err(b"[true;false]"),
            (JsonErrorKind::ExpectedCommaOrEndOfArray, 5)
        );
        assert_eq!(
            err(b"[true:false]"),
            (JsonErrorKind::ExpectedCommaOrEndOfArray, 5)
        );
        assert_eq!(
            err(b"[true}"),
            (JsonErrorKind::ExpectedCommaOrEndOfArray, 5)
        );
        assert_eq!(err(b"[true,,false]"), (JsonErrorKind::ExpectedValue, 6));
        assert_eq!(err(b"[,true]"), (JsonErrorKind::ExpectedValue, 1));
        assert_eq!(err(b"[true,]"), (JsonErrorKind::ExpectedValue, 6));
        assert_eq!(err(b"[true, ]"), (JsonErrorKind::ExpectedValue, 7));
        assert_eq!(err(b"[,]"), (JsonErrorKind::ExpectedValue, 1));
        assert_eq!(err(b"true,false"), (JsonErrorKind::TrailingData, 4));
    }

    // spec: RFC8259:1:4 RFC8259:5:4
    // RFC 8259, section 1 "Introduction", L166: "An array is an ordered
    // sequence of zero or more values."; section 5 "Arrays", L359: "There is
    // no requirement that the values in an array be of the same type." The
    // empty array parses; the elements, of every kind and nested, come in the
    // order of the text; the same elements in another order are another
    // array.
    #[test]
    fn an_array_keeps_the_order_of_elements_of_any_kind() {
        assert_eq!(array("[]"), []);
        assert_eq!(
            array(r#"[1, "a", null, true, [2, [3]], 1.5, false, []]"#),
            [
                Value::Number(Number::Int(1)),
                Value::String("a".into()),
                Value::Null,
                Value::Bool(true),
                Value::Array(vec![
                    Value::Number(Number::Int(2)),
                    Value::Array(vec![Value::Number(Number::Int(3))]),
                ]),
                Value::Number(Number::Float(1.5)),
                Value::Bool(false),
                Value::Array(vec![]),
            ]
        );
        assert_eq!(
            array("[3,1,2]"),
            [
                Value::Number(Number::Int(3)),
                Value::Number(Number::Int(1)),
                Value::Number(Number::Int(2)),
            ]
        );
        assert_ne!(parse(b"[1,2]"), parse(b"[2,1]"));
        assert_eq!(
            array("[[[]],[]]"),
            [
                Value::Array(vec![Value::Array(vec![])]),
                Value::Array(vec![])
            ]
        );
        assert_eq!(err(b"[[1,2],[3"), (JsonErrorKind::UnexpectedEnd, 9));
        assert_eq!(err(b"[[1,2]"), (JsonErrorKind::UnexpectedEnd, 6));
        assert_eq!(err(b"[[1,2]]]"), (JsonErrorKind::TrailingData, 7));
    }

    fn object(text: &str) -> Vec<Member<'_>> {
        match parse(text.as_bytes()) {
            Ok(Value::Object(members)) => members,
            other => panic!("{text}: not an object: {other:?}"),
        }
    }

    // spec: RFC8259:2:4 RFC8259:2:6 RFC8259:4:1 RFC8259:4:6
    // RFC 8259, section 4 "Objects", L318-L319: "An object structure is
    // represented as a pair of curly brackets surrounding zero or more
    // name/value pairs (or members)."; L324: "object = begin-object [ member
    // *( value-separator member ) ] end-object"; section 2, L263:
    // "begin-object = ws %x7B ws"; L267: "end-object = ws %x7D ws". This test
    // is the option left out: the empty object (note of row 4:6), with
    // whitespace on either side of each bracket, and each bracket missing or
    // replaced.
    #[test]
    fn an_empty_object_is_two_curly_brackets() {
        assert_eq!(parse(b"\x7B\x7D"), Ok(Value::Object(vec![])));
        assert_eq!(parse(b" { } "), Ok(Value::Object(vec![])));
        assert_eq!(parse(b"\n{\t\r}\n"), Ok(Value::Object(vec![])));
        assert_eq!(
            parse(b"[{},{}]"),
            Ok(Value::Array(vec![
                Value::Object(vec![]),
                Value::Object(vec![])
            ]))
        );
        assert_eq!(err(b"{"), (JsonErrorKind::UnexpectedEnd, 1));
        assert_eq!(err(b"{ "), (JsonErrorKind::UnexpectedEnd, 2));
        assert_eq!(err(b"}"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(err(b"{]"), (JsonErrorKind::ExpectedName, 1));
        assert_eq!(err(b"{)"), (JsonErrorKind::ExpectedName, 1));
        assert_eq!(err(b"<}"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(err(b"{}}"), (JsonErrorKind::TrailingData, 2));
    }

    /// Name, offset of the name and value of each member, in file order.
    fn listed<'v>(members: &'v [Member<'_>]) -> Vec<(&'v str, usize, &'v Value<'v>)> {
        members
            .iter()
            .map(|member| (&*member.name, member.offset, &member.value))
            .collect()
    }

    // spec: RFC8259:2:7 RFC8259:4:3 RFC8259:4:7
    // RFC 8259, section 4 "Objects", L327: "member = string name-separator
    // value"; L320-L321: "A single colon comes after each name, separating
    // the name from the value."; section 2, L269: "name-separator = ws %x3A
    // ws". One member, whitespace on either side of the colon; the colon
    // missing, doubled or replaced; the value missing. The offset of a
    // member is that of the quotation mark that opens its name (phase plan
    // E0, 2.2).
    #[test]
    fn a_member_is_a_name_a_colon_and_a_value() {
        assert_eq!(listed(&object("{\"a\"\x3Anull}")), [("a", 1, &Value::Null)]);
        assert_eq!(
            listed(&object("{ \"a\" : true }")),
            [("a", 2, &Value::Bool(true))]
        );
        assert_eq!(
            listed(&object("{\"a\"\t:\n[1]}")),
            [("a", 1, &Value::Array(vec![Value::Number(Number::Int(1))]))]
        );
        assert_eq!(
            listed(&object(r#"{"k":{"n":{}}}"#)),
            [(
                "k",
                1,
                &Value::Object(vec![Member {
                    name: "n".into(),
                    offset: 6,
                    value: Value::Object(vec![]),
                }])
            )]
        );
        assert_eq!(err(br#"{"a"}"#), (JsonErrorKind::ExpectedColon, 4));
        assert_eq!(err(br#"{"a" null}"#), (JsonErrorKind::ExpectedColon, 5));
        assert_eq!(err(br#"{"a"=null}"#), (JsonErrorKind::ExpectedColon, 4));
        assert_eq!(err(br#"{"a",null}"#), (JsonErrorKind::ExpectedColon, 4));
        assert_eq!(err(br#"{"a"::null}"#), (JsonErrorKind::ExpectedValue, 5));
        assert_eq!(err(br#"{"a":}"#), (JsonErrorKind::ExpectedValue, 5));
        assert_eq!(err(br#"{"a": }"#), (JsonErrorKind::ExpectedValue, 6));
        assert_eq!(err(br#"{"a""#), (JsonErrorKind::UnexpectedEnd, 4));
        assert_eq!(err(br#"{"a":"#), (JsonErrorKind::UnexpectedEnd, 5));
        assert_eq!(err(br#"{"a":null"#), (JsonErrorKind::UnexpectedEnd, 9));
        assert_eq!(
            err(br#"{"a":null]"#),
            (JsonErrorKind::ExpectedCommaOrEndOfObject, 9)
        );
        assert_eq!(err(br#"{"a"#), (JsonErrorKind::UnexpectedEnd, 3));
        assert_eq!(err(br#""a":null"#), (JsonErrorKind::TrailingData, 3));
    }

    // spec: RFC8259:2:8 RFC8259:4:4 RFC8259:4:6
    // RFC 8259, section 4 "Objects", L321-L322: "A single comma separates a
    // value from a following name."; L324 (the object production: "*(
    // value-separator member )"); section 2, L271 (value-separator). Two
    // and three members in file order, whitespace on either side of the
    // comma; the comma missing, doubled, leading, trailing or replaced (note
    // of row 4:4).
    #[test]
    fn members_are_separated_by_single_commas() {
        assert_eq!(
            listed(&object("{\"a\":1\x2C\"b\":2}")),
            [
                ("a", 1, &Value::Number(Number::Int(1))),
                ("b", 7, &Value::Number(Number::Int(2))),
            ]
        );
        assert_eq!(
            listed(&object("{\"z\":null ,\n \"y\":true\t,\"x\":false}")),
            [
                ("z", 1, &Value::Null),
                ("y", 13, &Value::Bool(true)),
                ("x", 23, &Value::Bool(false)),
            ]
        );
        assert_eq!(
            err(br#"{"a":1 "b":2}"#),
            (JsonErrorKind::ExpectedCommaOrEndOfObject, 7)
        );
        assert_eq!(
            err(br#"{"a":1;"b":2}"#),
            (JsonErrorKind::ExpectedCommaOrEndOfObject, 6)
        );
        assert_eq!(
            err(br#"{"a":1:"b":2}"#),
            (JsonErrorKind::ExpectedCommaOrEndOfObject, 6)
        );
        assert_eq!(err(br#"{"a":1,,"b":2}"#), (JsonErrorKind::ExpectedName, 7));
        assert_eq!(err(br#"{,"a":1}"#), (JsonErrorKind::ExpectedName, 1));
        assert_eq!(err(br#"{"a":1,}"#), (JsonErrorKind::ExpectedName, 7));
        assert_eq!(err(br#"{"a":1, }"#), (JsonErrorKind::ExpectedName, 8));
        assert_eq!(err(br#"{"a":1,"#), (JsonErrorKind::UnexpectedEnd, 7));
        assert_eq!(err(br#"{"a":1,"b"}"#), (JsonErrorKind::ExpectedColon, 10));
        assert_eq!(err(br#"{"a":1,"b":}"#), (JsonErrorKind::ExpectedValue, 11));
    }

    // spec: RFC8259:4:2
    // RFC 8259, section 4 "Objects", L319-L320: "A name is a string." A name is
    // read as any string is (escapes included); a number, a literal, an
    // array, an object or a bare word in the place of a name is rejected at
    // its first byte.
    #[test]
    fn a_name_is_a_string() {
        assert_eq!(
            listed(&object(r#"{"a\nb":1,"":2}"#)),
            [
                ("a\nb", 1, &Value::Number(Number::Int(1))),
                ("", 10, &Value::Number(Number::Int(2))),
            ]
        );
        assert_eq!(err(b"{1:2}"), (JsonErrorKind::ExpectedName, 1));
        assert_eq!(err(b"{null:2}"), (JsonErrorKind::ExpectedName, 1));
        assert_eq!(err(b"{true:2}"), (JsonErrorKind::ExpectedName, 1));
        assert_eq!(err(b"{[]:2}"), (JsonErrorKind::ExpectedName, 1));
        assert_eq!(err(b"{{}:2}"), (JsonErrorKind::ExpectedName, 1));
        assert_eq!(err(b"{a:2}"), (JsonErrorKind::ExpectedName, 1));
        assert_eq!(err(b"{'a':2}"), (JsonErrorKind::ExpectedName, 1));
        assert_eq!(err(b"{\"a\x01\":2}"), (JsonErrorKind::ControlCharacter, 3));
        assert_eq!(err(b"{\"a"), (JsonErrorKind::UnexpectedEnd, 3));
    }

    // spec: RFC8259:4:5 RFC8259:4:9 RFC8259:9:1
    // RFC 8259, section 4 "Objects", L322: "The names within an object SHOULD
    // be unique."; L331-L333: "When the names within an object are not
    // unique, the behavior of software that receives such an object is
    // unpredictable."; section 9 "Parsers", L543-L544: "A JSON parser MUST
    // accept all texts that conform to the JSON grammar." The grammar
    // allows a repeated name, so `parse` accepts it and reports every member
    // in file order with the offset of its name; reporting the error is the
    // work of `Document::strict`, one layer above (phase plan E0, 4.1).
    #[test]
    fn repeated_names_are_accepted_and_all_reported_in_file_order() {
        assert_eq!(
            listed(&object(r#"{"a":1,"a":2}"#)),
            [
                ("a", 1, &Value::Number(Number::Int(1))),
                ("a", 7, &Value::Number(Number::Int(2))),
            ]
        );
        assert_eq!(
            listed(&object(r#"{"a":1,"b":2,"a":1}"#)),
            [
                ("a", 1, &Value::Number(Number::Int(1))),
                ("b", 7, &Value::Number(Number::Int(2))),
                ("a", 13, &Value::Number(Number::Int(1))),
            ]
        );
        // Equal only after unescaping: both are the name a\b.
        assert_eq!(
            listed(&object(r#"{"a\\b":1,"a\u005Cb":2}"#)),
            [
                ("a\\b", 1, &Value::Number(Number::Int(1))),
                ("a\\b", 10, &Value::Number(Number::Int(2))),
            ]
        );
    }

    /// `depth` arrays, one inside the other, around `inner`.
    fn nested(open: &str, depth: usize, inner: &str, close: &str) -> String {
        format!("{}{inner}{}", open.repeat(depth), close.repeat(depth))
    }

    // spec: RFC8259:9:4
    // RFC 8259, section 9 "Parsers", L548-L549: "An implementation may set
    // limits on the maximum depth of nesting." Ours is 64 open arrays and
    // objects (phase plan E0, 2.2): 64 are accepted, the 65th is an error at
    // its opening bracket, whether the nesting is of arrays, of objects or of
    // both. Arrays side by side do not count as nesting.
    #[test]
    fn nesting_of_64_is_accepted_and_of_65_is_rejected() {
        let mut value = parse(nested("[", 64, "", "]").leak().as_bytes()).unwrap();
        for _ in 0..63 {
            let Value::Array(mut elements) = value else {
                panic!("not an array: {value:?}");
            };
            assert_eq!(elements.len(), 1);
            value = elements.remove(0);
        }
        assert_eq!(value, Value::Array(Vec::new()));
        assert_eq!(
            err(nested("[", 65, "", "]").as_bytes()),
            (JsonErrorKind::TooDeep, 64)
        );
        // 64 objects hold a scalar; one more does not fit. Each level is the
        // five bytes {"a":, so the 65th opens at offset 320.
        assert!(parse(nested("{\"a\":", 64, "1", "}").as_bytes()).is_ok());
        assert_eq!(
            err(nested("{\"a\":", 65, "1", "}").as_bytes()),
            (JsonErrorKind::TooDeep, 320)
        );
        // Mixed: 32 times [{"a": is 64 levels of six bytes per pair.
        assert!(parse(nested("[{\"a\":", 32, "null", "}]").as_bytes()).is_ok());
        assert_eq!(
            err(nested("[{\"a\":", 32, "[]", "}]").as_bytes()),
            (JsonErrorKind::TooDeep, 192)
        );
        assert_eq!(
            err(nested("[{\"a\":", 32, "{}", "}]").as_bytes()),
            (JsonErrorKind::TooDeep, 192)
        );
        // An unclosed 65th level is still the depth error, not the end of text.
        assert_eq!(err("[".repeat(65).as_bytes()), (JsonErrorKind::TooDeep, 64));
        // 100 arrays side by side inside one are depth 2.
        let wide = format!("[{}[]]", "[],".repeat(99));
        assert_eq!(array(wide.leak()).len(), 100);
    }

    // spec: RFC8259:9:3
    // RFC 8259, section 9 "Parsers", L547-L548: "An implementation may set
    // limits on the size of texts that it accepts." The caller sets ours: a
    // text of exactly the limit is read, one byte more is an error at the
    // offset of the first byte beyond the limit, before anything is read (the
    // longer text here is not even valid JSON up to the limit). `parse` sets
    // no limit.
    #[test]
    fn a_text_of_the_size_limit_is_accepted_and_one_byte_more_is_rejected() {
        assert_eq!(
            parse_within(b"[1,2]", 5),
            Ok(Value::Array(vec![
                Value::Number(Number::Int(1)),
                Value::Number(Number::Int(2))
            ]))
        );
        assert_eq!(
            parse_within(b"[1,2] ", 5),
            Err(JsonError {
                offset: 5,
                kind: JsonErrorKind::TooLong
            })
        );
        assert_eq!(
            parse_within(b"]\xFF", 1),
            Err(JsonError {
                offset: 1,
                kind: JsonErrorKind::TooLong
            })
        );
        assert_eq!(parse_within(b"1", 1), Ok(Value::Number(Number::Int(1))));
        assert_eq!(
            parse_within(b"1", 0),
            Err(JsonError {
                offset: 0,
                kind: JsonErrorKind::TooLong
            })
        );
        // The limit bounds the size only; what is wrong inside it is reported
        // as ever.
        assert_eq!(
            parse_within(b"", 0),
            Err(JsonError {
                offset: 0,
                kind: JsonErrorKind::UnexpectedEnd
            })
        );
        assert_eq!(parse_within(b"null", usize::MAX), Ok(Value::Null));
    }

    // spec: none - rules, "Rules that are never broken", 9: "Hostile input
    // never panics, hangs or exhausts memory. Parsers and decoders return
    // errors"; phase plan E0, 4.6: "JSON `parse(write(v)) == v` and
    // totality on arbitrary bytes". The bytes are either arbitrary (up to
    // 24) or up to 24 pieces of JSON texts and of what is not allowed in
    // one. `parse` returns (a panic ends the test); an error points into
    // the text or at its end; only UTF-8 is accepted; the size limit
    // changes nothing at the length of the text and refuses it one below.
    #[test]
    fn parse_is_total_on_generated_bytes() {
        const PIECES: [&[u8]; 32] = [
            b"[",
            b"]",
            b"{",
            b"}",
            b":",
            b",",
            b"\"",
            b"\\",
            b"u",
            b"D834",
            b"DD1E",
            b"0",
            b"-",
            b"1",
            b".",
            b"e",
            b"+",
            b"true",
            b"null",
            b"false",
            b" ",
            b"\n",
            b"a",
            b"\x00",
            b"\xff",
            b"\xc3",
            b"\xa9",
            b"\xed\xa0\x80",
            b"\xef\xbb\xbf",
            b"\xf0\x9d\x84\x9e",
            b"\"a\"",
            b"1e400",
        ];
        crate::prop::check(
            "json_parse_is_total",
            crate::prop::cases(),
            |source| {
                if source.bool() {
                    source.bytes(24)
                } else {
                    source
                        .list(24, |s| s.pick(&PIECES).copied().unwrap_or(b"["))
                        .concat()
                }
            },
            |bytes| {
                let result = parse(bytes);
                match &result {
                    Err(error) if error.offset > bytes.len() => {
                        return Err(format!("{error:?} points past the end"));
                    }
                    Ok(value) if std::str::from_utf8(bytes).is_err() => {
                        return Err(format!("not UTF-8, read as {value:?}"));
                    }
                    _ => {}
                }
                let within = parse_within(bytes, bytes.len());
                if within != result {
                    return Err(format!("{result:?}, within its length {within:?}"));
                }
                if let Some(short) = bytes.len().checked_sub(1) {
                    let refused = parse_within(bytes, short);
                    let expected = Err(JsonError {
                        offset: short,
                        kind: JsonErrorKind::TooLong,
                    });
                    if refused != expected {
                        return Err(format!("one byte too long: {refused:?}"));
                    }
                }
                Ok(())
            },
        );
    }
}
