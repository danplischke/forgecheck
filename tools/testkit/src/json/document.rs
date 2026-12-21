//! The strict layer above the reader: a value in which no object holds a
//! name twice, and which can therefore be asked for a member by name.

use super::{JsonError, JsonErrorKind, MAX_DEPTH, Value, first_repeat};

/// A value in which every object has distinct names.
#[derive(Debug, Clone, PartialEq)]
pub struct Document<'a> {
    root: Value<'a>,
}

/// A value inside a [`Document`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Node<'d, 'a> {
    value: &'d Value<'a>,
}

impl<'a> Document<'a> {
    /// Accepts `value` if no object in it, at any depth, has two members
    /// whose names are equal after unescaping.
    pub fn strict(value: Value<'a>) -> Result<Document<'a>, JsonError> {
        check(&value, 0)?;
        Ok(Document { root: value })
    }

    /// The whole value.
    pub fn root(&self) -> Node<'_, 'a> {
        Node { value: &self.root }
    }

    /// The member `name` of the value, if it is an object and has one.
    pub fn get(&self, name: &str) -> Option<Node<'_, 'a>> {
        self.root().get(name)
    }
}

/// Reports the first repeated name of `value`: an object is checked before
/// the objects inside it, and those in the order of the text. `depth` arrays
/// and objects are open around `value`; the function calls itself once for
/// each level, and at most [`MAX_DEPTH`] times.
fn check(value: &Value<'_>, depth: usize) -> Result<(), JsonError> {
    // mutant-equivalent: (`>=` to `==` only) depth starts at 0 and grows by one per call, and
    // the call at MAX_DEPTH returns, so depth never exceeds it
    if matches!(value, Value::Array(_) | Value::Object(_)) && depth >= MAX_DEPTH {
        return Err(JsonError {
            offset: 0,
            kind: JsonErrorKind::TooDeep,
        });
    }
    match value {
        Value::Object(members) => {
            if let Some(member) = first_repeat(members) {
                return Err(JsonError {
                    offset: member.offset,
                    kind: JsonErrorKind::RepeatedName(member.name.to_string()),
                });
            }
            members
                .iter()
                .try_for_each(|member| check(&member.value, depth + 1))
        }
        Value::Array(elements) => elements
            .iter()
            .try_for_each(|element| check(element, depth + 1)),
        _ => Ok(()),
    }
}

impl<'d, 'a> Node<'d, 'a> {
    /// The value itself.
    pub fn value(&self) -> &'d Value<'a> {
        self.value
    }

    /// The member `name` of this value, if it is an object and has one.
    ///
    /// The members are searched in order, which costs time in proportion
    /// to their number for each call. An index by name would answer
    /// faster and would cost an allocation for every object of every
    /// document, asked or not; the documents of the tools have objects of
    /// a few members.
    pub fn get(&self, name: &str) -> Option<Node<'d, 'a>> {
        self.value
            .members()?
            .iter()
            .find(|member| member.name == name)
            .map(|member| Node {
                value: &member.value,
            })
    }

    /// The elements of this value in order, if it is an array.
    pub fn elements(&self) -> Option<impl Iterator<Item = Node<'d, 'a>> + use<'d, 'a>> {
        match self.value {
            Value::Array(elements) => Some(elements.iter().map(|value| Node { value })),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Member, Number, parse};
    use super::*;
    use std::borrow::Cow;

    fn read(text: &str) -> Value<'_> {
        match parse(text.as_bytes()) {
            Ok(value) => value,
            Err(error) => panic!("{text}: {error:?}"),
        }
    }

    fn refused(text: &str) -> (JsonErrorKind, usize) {
        match Document::strict(read(text)) {
            Ok(document) => panic!("{text}: accepted as {document:?}"),
            Err(error) => (error.kind, error.offset),
        }
    }

    fn repeated(name: &str) -> JsonErrorKind {
        JsonErrorKind::RepeatedName(name.to_string())
    }

    // spec: none - phase plan E0, 4.1: our tools refuse ambiguous input one
    // layer above the parser. `Document::strict` rejects an object with two
    // members of one name and names the member and the offset of the second
    // name (phase plan E0, 2.2); RFC 8259 itself allows the text (row
    // RFC8259:4:5 is a SHOULD on the generator).
    #[test]
    fn strict_rejects_a_repeated_name_with_the_offset_of_the_second() {
        assert_eq!(refused(r#"{"a":1,"a":2}"#), (repeated("a"), 7));
        assert_eq!(refused(r#"{"a":1,"a":1}"#), (repeated("a"), 7));
        assert_eq!(
            refused(r#" {"b":0, "a":1, "c":2, "a":3, "a":4}"#),
            (repeated("a"), 23)
        );
        assert_eq!(refused(r#"{"":1,"":2}"#), (repeated(""), 6));
        // Of two repeated names, the one whose second occurrence is first.
        assert_eq!(refused(r#"{"x":1,"y":2,"y":3,"x":4}"#), (repeated("y"), 13));
        assert!(Document::strict(read(r#"{"a":1,"A":2,"aa":3}"#)).is_ok());
        assert!(Document::strict(read("{}")).is_ok());
        assert!(Document::strict(read("null")).is_ok());
    }

    // spec: none - phase plan E0, 4.1: our tools refuse ambiguous input one
    // layer above the parser, also when the names differ only in escaping.
    // The names are those of row RFC8259:8.3:3 (RFC 8259, section 8.3,
    // L532-L536 for the comparison of row RFC8259:8.3:1, and L536-L539: "a\\b" and "a\u005Cb"), which are one name once unescaped.
    // spec: RFC8259:8.3:1 RFC8259:8.3:3
    #[test]
    fn strict_compares_names_after_unescaping() {
        assert_eq!(
            refused(r#"{"a\\b":1,"a\u005Cb":2}"#),
            (repeated("a\\b"), 10)
        );
        assert_eq!(
            refused(r#"{"a\u005Cb":1,"a\\b":2}"#),
            (repeated("a\\b"), 14)
        );
        assert_eq!(refused(r#"{"\u0061":1,"a":2}"#), (repeated("a"), 12));
        assert_eq!(
            refused("{\"\u{e9}\":1,\"\\u00E9\":2}"),
            (repeated("\u{e9}"), 8)
        );
        // Different after unescaping: a reverse solidus and a solidus.
        assert!(Document::strict(read(r#"{"a\\b":1,"a\/b":2}"#)).is_ok());
    }

    // spec: none - phase plan E0, 4.1: our tools refuse ambiguous input one
    // layer above the parser. The check reaches every object of the value: in
    // an array, in a member, at any depth; the offset is that of the second
    // name in the text. An outer object is checked before the objects in it.
    #[test]
    fn strict_checks_every_object_of_the_value() {
        assert_eq!(refused(r#"[{"a":1,"a":2}]"#), (repeated("a"), 8));
        assert_eq!(refused(r#"[1,[2,{"a":1,"a":2}]]"#), (repeated("a"), 13));
        assert_eq!(refused(r#"{"k":{"a":1,"a":2}}"#), (repeated("a"), 12));
        assert_eq!(
            refused(r#"{"k":1,"l":[{"m":{"a":1,"b":2,"a":3}}]}"#),
            (repeated("a"), 30)
        );
        assert_eq!(refused(r#"[{"a":1},{"b":1,"b":2}]"#), (repeated("b"), 16));
        assert_eq!(refused(r#"{"x":{"a":1,"a":2},"x":0}"#), (repeated("x"), 19));
        // The same name in different objects is no repetition.
        assert!(Document::strict(read(r#"[{"a":1},{"a":{"a":[{"a":2}]}}]"#)).is_ok());
    }

    // spec: none - phase plan E0, 2.2: the depth limit of 64 holds for every
    // value the tools work on. A value that was read is never deeper; one
    // that was built by hand may be, and `strict` refuses it (at offset 0,
    // since it has no text) instead of following it to any depth.
    #[test]
    fn strict_refuses_a_value_nested_deeper_than_64() {
        fn arrays(depth: usize) -> Value<'static> {
            let mut value = Value::Array(Vec::new());
            for _ in 1..depth {
                value = Value::Array(vec![value]);
            }
            value
        }
        fn objects(depth: usize) -> Value<'static> {
            let mut value = Value::Null;
            for _ in 0..depth {
                value = Value::Object(vec![Member {
                    name: Cow::Borrowed("a"),
                    offset: 0,
                    value,
                }]);
            }
            value
        }
        assert!(Document::strict(arrays(64)).is_ok());
        assert_eq!(
            Document::strict(arrays(65)).map_err(|e| (e.kind, e.offset)),
            Err((JsonErrorKind::TooDeep, 0))
        );
        assert!(Document::strict(objects(64)).is_ok());
        assert_eq!(
            Document::strict(objects(65)).map_err(|e| (e.kind, e.offset)),
            Err((JsonErrorKind::TooDeep, 0))
        );
    }

    // spec: none - phase plan E0, 2.2: `Document` offers `get(name)`, the
    // lookup that `Value` does not have. It finds the one member of that
    // name, compares names unescaped (RFC 8259, section 8.3, L532-L536, row
    // RFC8259:8.3:1), and answers `None`
    // for a name the object has not and for a value that is not an object.
    // spec: RFC8259:8.3:1
    #[test]
    fn get_finds_the_member_of_a_name() {
        let document = Document::strict(read(
            r#"{"a":1,"b":{"c":[true,{"d":"x"}]},"e\\f":null,"":2,"A":3}"#,
        ))
        .unwrap();
        assert_eq!(
            document.get("a").unwrap().value(),
            &Value::Number(Number::Int(1))
        );
        assert_eq!(
            document.get("A").unwrap().value(),
            &Value::Number(Number::Int(3))
        );
        assert_eq!(
            document.get("").unwrap().value(),
            &Value::Number(Number::Int(2))
        );
        assert_eq!(document.get("e\\f").unwrap().value(), &Value::Null);
        assert!(document.get("e\\\\f").is_none());
        assert!(document.get("c").is_none());
        assert!(document.get("aa").is_none());
        let b = document.get("b").unwrap();
        assert_eq!(b.value(), &read(r#"{"c":[true,{"d":"x"}]}"#));
        let c = b.get("c").unwrap();
        assert_eq!(c.value(), &read(r#"[true,{"d":"x"}]"#));
        assert!(c.get("d").is_none());
        assert!(document.get("a").unwrap().get("a").is_none());
        assert_eq!(
            document.root().value(),
            &read(r#"{"":2,"A":3,"a":1,"b":{"c":[true,{"d":"x"}]},"e\\f":null}"#)
        );
        assert_eq!(document.root().get("a"), document.get("a"));
        let scalar = Document::strict(read("\"a\"")).unwrap();
        assert!(scalar.get("a").is_none());
    }

    // spec: none - phase plan E0, 2.2: lookup by name exists only on the
    // strict layer, so the way from a document into an array must stay on
    // that layer: `elements` yields the elements in order as nodes, on which
    // `get` works again; a value that is not an array has no elements.
    #[test]
    fn elements_yields_the_elements_of_an_array_in_order() {
        let document = Document::strict(read(r#"{"l":[{"n":1},{"n":2},3],"e":[]}"#)).unwrap();
        let nodes: Vec<Node<'_, '_>> = document.get("l").unwrap().elements().unwrap().collect();
        assert_eq!(nodes.len(), 3);
        assert_eq!(
            nodes[0].get("n").unwrap().value(),
            &Value::Number(Number::Int(1))
        );
        assert_eq!(
            nodes[1].get("n").unwrap().value(),
            &Value::Number(Number::Int(2))
        );
        assert_eq!(nodes[2].value(), &Value::Number(Number::Int(3)));
        assert_eq!(document.get("e").unwrap().elements().unwrap().count(), 0);
        assert!(document.root().elements().is_none());
        assert!(nodes[2].elements().is_none());
    }
}
