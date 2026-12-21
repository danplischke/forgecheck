//! A small subset of JSON Schema for the outputs of the tools: the
//! keywords `type` (one name or a list of names), `enum`, `required`,
//! `properties`, `additionalProperties` (only `false`) and `items`; and the
//! check that a schema admits document text only where it is marked
//! (docs/plan.md 3.13).

use super::{Document, Number, Value};

/// Why a document does not match a schema, or why the schema is none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaError {
    /// Where: the member names and array indices that lead from the top of
    /// the document to the value, or, for [`SchemaErrorKind::Schema`], from
    /// the top of the schema to the place that is wrong.
    pub path: Vec<String>,
    /// What.
    pub kind: SchemaErrorKind,
}

/// What is wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchemaErrorKind {
    /// The schema itself is not one of the subset; the text says why.
    Schema(&'static str),
    /// The value is not of the type the schema names.
    Type(&'static str),
    /// The value equals none of the values of `enum`.
    Enum,
    /// The object lacks this member, which `required` lists.
    Required(String),
    /// The value is of none of the types that a list in `type` names.
    TypeOf(Vec<&'static str>),
    /// The object has this member, which `properties` does not list while
    /// `additionalProperties` is `false`.
    Additional(String),
}

/// The places of `schema` that admit free text outside a member named
/// `mark`, each as the keywords and names that lead to it from the top of
/// the schema, in the order of the schema.
///
/// A place admits no free text when the schema there has an `enum`, or a
/// `type` whose names include no `string`, include `object` only with
/// `additionalProperties: false` and include `array` only with `items`; the
/// schemas of its members and elements are then looked at in turn. A
/// schema without `type` or `enum` admits anything. The schema of a member
/// named `mark` is not looked at: that is where text from a document
/// belongs (docs/plan.md 3.13; E1 plan 2.9 names the mark
/// `document_content`).
pub fn unmarked_free_text(
    schema: &Document<'_>,
    mark: &str,
) -> Result<Vec<Vec<String>>, SchemaError> {
    let schema = compile(schema.root().value(), &mut Vec::new())?;
    let mut places = Vec::new();
    collect_unmarked(&schema, mark, &mut Vec::new(), &mut places);
    Ok(places)
}

/// Adds to `places` each place at or below `schema`, which stands at
/// `path`, that admits free text outside `mark`.
fn collect_unmarked(
    schema: &Schema<'_, '_>,
    mark: &str,
    path: &mut Vec<String>,
    places: &mut Vec<Vec<String>>,
) {
    if schema.choices.is_some() {
        return;
    }
    let names: &[&str] = match &schema.kind {
        None => {
            places.push(path.clone());
            return;
        }
        Some(Kind::One(name)) => core::slice::from_ref(name),
        Some(Kind::Any(names)) => names,
    };
    let admits = |name: &str| names.contains(&name);
    if admits("string")
        || (admits("object") && !schema.closed)
        || (admits("array") && schema.items.is_none())
    {
        places.push(path.clone());
        return;
    }
    if admits("object") {
        for (name, property) in &schema.properties {
            if *name == mark {
                continue;
            }
            path.push("properties".to_string());
            path.push(name.to_string());
            collect_unmarked(property, mark, path, places);
            path.truncate(path.len() - 2);
        }
    }
    if let (true, Some(items)) = (admits("array"), &schema.items) {
        path.push("items".to_string());
        collect_unmarked(items, mark, path, places);
        path.pop();
    }
}

/// Checks `document` against `schema`.
pub fn check_schema(document: &Document<'_>, schema: &Document<'_>) -> Result<(), SchemaError> {
    let schema = compile(schema.root().value(), &mut Vec::new())?;
    validate(document.root().value(), &schema, &mut Vec::new())
}

/// A schema, read once into the form the check works on.
#[derive(Default)]
struct Schema<'s, 'a> {
    /// `type`: the name, or the list of names.
    kind: Option<Kind>,
    /// `enum`: the values.
    choices: Option<&'s [Value<'a>]>,
    /// `required`: the names.
    required: Vec<&'s str>,
    /// `properties`: the names and their schemas, in the order of the
    /// schema.
    properties: Vec<(&'s str, Schema<'s, 'a>)>,
    /// `items`: the schema of every element.
    items: Option<Box<Schema<'s, 'a>>>,
    /// `additionalProperties: false`: no member but those of `properties`.
    closed: bool,
}

/// The value of `type`.
enum Kind {
    /// One name.
    One(&'static str),
    /// A list of names, none twice, in the order of the schema.
    Any(Vec<&'static str>),
}

/// The name of `TYPES` that `value` is, if it is one.
fn type_name(value: &Value<'_>) -> Option<&'static str> {
    TYPES
        .iter()
        .find(|known| matches!(value, Value::String(name) if name == *known))
        .copied()
}

/// The names `type` may have.
const TYPES: [&str; 7] = [
    "null", "boolean", "object", "array", "number", "string", "integer",
];

fn error<T>(path: &[String], kind: SchemaErrorKind) -> Result<T, SchemaError> {
    Err(SchemaError {
        path: path.to_vec(),
        kind,
    })
}

/// Reads the schema `value`, which stands at `path` in the schema document,
/// and with it every schema inside it. The function calls itself for each
/// schema inside a schema, which a [`Document`] nests at most
/// [`MAX_DEPTH`](super::MAX_DEPTH) deep.
fn compile<'s, 'a>(
    value: &'s Value<'a>,
    path: &mut Vec<String>,
) -> Result<Schema<'s, 'a>, SchemaError> {
    let Some(members) = value.members() else {
        return error(path, SchemaErrorKind::Schema("a schema must be an object"));
    };
    let mut schema = Schema::default();
    for member in members {
        path.push(member.name.to_string());
        match (member.name.as_ref(), &member.value) {
            ("type", Value::Array(list)) => {
                if list.is_empty() {
                    return error(path, SchemaErrorKind::Schema("type lists no name"));
                }
                let mut names = Vec::with_capacity(list.len());
                for value in list {
                    let Some(name) = type_name(value) else {
                        return error(path, SchemaErrorKind::Schema("unknown type name"));
                    };
                    if names.contains(&name) {
                        return error(path, SchemaErrorKind::Schema("type lists a name twice"));
                    }
                    names.push(name);
                }
                schema.kind = Some(Kind::Any(names));
            }
            ("type", value) => {
                let Some(name) = type_name(value) else {
                    return error(path, SchemaErrorKind::Schema("unknown type name"));
                };
                schema.kind = Some(Kind::One(name));
            }
            ("additionalProperties", Value::Bool(false)) => schema.closed = true,
            ("additionalProperties", _) => {
                return error(
                    path,
                    SchemaErrorKind::Schema("additionalProperties must be false"),
                );
            }
            ("enum", Value::Array(choices)) => schema.choices = Some(choices),
            ("enum", _) => {
                return error(path, SchemaErrorKind::Schema("enum must be an array"));
            }
            ("required", value) => {
                let Value::Array(names) = value else {
                    return error(path, REQUIRED_SHAPE);
                };
                for name in names {
                    let Value::String(name) = name else {
                        return error(path, REQUIRED_SHAPE);
                    };
                    schema.required.push(name);
                }
            }
            ("properties", value) => {
                let Some(properties) = value.members() else {
                    return error(
                        path,
                        SchemaErrorKind::Schema("properties must be an object"),
                    );
                };
                for property in properties {
                    path.push(property.name.to_string());
                    let compiled = compile(&property.value, path)?;
                    schema.properties.push((&property.name, compiled));
                    path.pop();
                }
            }
            ("items", value) => schema.items = Some(Box::new(compile(value, path)?)),
            _ => return error(path, SchemaErrorKind::Schema("unknown keyword")),
        }
        path.pop();
    }
    Ok(schema)
}

const REQUIRED_SHAPE: SchemaErrorKind =
    SchemaErrorKind::Schema("required must be an array of strings");

/// Whether `value` is of the kind that the type name `name` stands for.
fn is_of_type(value: &Value<'_>, name: &str) -> bool {
    match value {
        Value::Null => name == "null",
        Value::Bool(_) => name == "boolean",
        Value::Object(_) => name == "object",
        Value::Array(_) => name == "array",
        Value::String(_) => name == "string",
        // An integer is a number whose text had neither fraction nor
        // exponent (and fits `i64`): `1.0` and `1e2` are numbers only.
        Value::Number(Number::Int(_)) => name == "number" || name == "integer",
        Value::Number(Number::Float(_)) => name == "number",
    }
}

/// Checks `value`, which stands at `path` in the document, against `schema`.
fn validate(
    value: &Value<'_>,
    schema: &Schema<'_, '_>,
    path: &mut Vec<String>,
) -> Result<(), SchemaError> {
    match &schema.kind {
        Some(Kind::One(name)) if !is_of_type(value, name) => {
            return error(path, SchemaErrorKind::Type(name));
        }
        Some(Kind::Any(names)) if !names.iter().any(|name| is_of_type(value, name)) => {
            return error(path, SchemaErrorKind::TypeOf(names.clone()));
        }
        _ => {}
    }
    if let Some(choices) = schema.choices
        && !choices.contains(value)
    {
        return error(path, SchemaErrorKind::Enum);
    }
    if let Some(members) = value.members() {
        for name in &schema.required {
            if !members.iter().any(|member| member.name == *name) {
                return error(path, SchemaErrorKind::Required(name.to_string()));
            }
        }
        if schema.closed
            && let Some(extra) = members.iter().find(|member| {
                !schema
                    .properties
                    .iter()
                    .any(|(name, _)| member.name == *name)
            })
        {
            return error(path, SchemaErrorKind::Additional(extra.name.to_string()));
        }
        for (name, property) in &schema.properties {
            if let Some(member) = members.iter().find(|member| member.name == *name) {
                path.push(name.to_string());
                validate(&member.value, property, path)?;
                path.pop();
            }
        }
    }
    if let (Value::Array(elements), Some(items)) = (value, &schema.items) {
        for (index, element) in elements.iter().enumerate() {
            path.push(index.to_string());
            validate(element, items, path)?;
            path.pop();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::parse;
    use super::*;

    fn document(text: &str) -> Document<'_> {
        match parse(text.as_bytes()).and_then(Document::strict) {
            Ok(document) => document,
            Err(error) => panic!("{text}: {error:?}"),
        }
    }

    /// The outcome of checking the text `instance` against the text
    /// `schema`: the path and the kind of the error, if any.
    fn check(instance: &str, schema: &str) -> Result<(), (Vec<String>, SchemaErrorKind)> {
        check_schema(&document(instance), &document(schema)).map_err(|e| (e.path, e.kind))
    }

    fn at(path: &[&str], kind: SchemaErrorKind) -> Result<(), (Vec<String>, SchemaErrorKind)> {
        Err((path.iter().map(|s| s.to_string()).collect(), kind))
    }

    // spec: none - phase plan E0, 2.2: `check_schema` for the subset type,
    // required, properties, items, enum. `type` names one of the six kinds
    // of value of RFC 8259 (with `boolean` for the two literal names) or
    // `integer`; the value must be of that kind. An integer is a number
    // written without fraction and exponent. The table below is written by
    // hand: texts of each kind against each type name.
    #[test]
    fn type_names_the_kind_of_the_value() {
        let types = [
            "null", "boolean", "object", "array", "number", "string", "integer",
        ];
        // (text, the type names that accept it)
        let table: [(&str, &[&str]); 11] = [
            ("null", &["null"]),
            ("true", &["boolean"]),
            ("false", &["boolean"]),
            ("{}", &["object"]),
            ("[]", &["array"]),
            ("1", &["number", "integer"]),
            ("1.5", &["number"]),
            ("\"null\"", &["string"]),
            ("-3", &["number", "integer"]),
            ("1.0", &["number"]),
            ("1e2", &["number"]),
        ];
        for (text, accepted) in table {
            for name in types {
                let schema = format!("{{\"type\":\"{name}\"}}");
                let expected = if accepted.contains(&name) {
                    Ok(())
                } else {
                    at(&[], SchemaErrorKind::Type(name))
                };
                assert_eq!(check(text, &schema), expected, "{text} as {name}");
            }
        }
    }

    // spec: none - phase plan E0, 2.2: `check_schema` for the subset type,
    // required, properties, items, enum. `enum` lists values; the value must
    // equal one of them, by the equality of `Value` (objects as multisets
    // of members; an integer and a non-integer number differ).
    #[test]
    fn enum_lists_the_values_allowed() {
        let schema = r#"{"enum":["a",1,null,[1,2],{"k":1,"l":2}]}"#;
        assert_eq!(check("\"a\"", schema), Ok(()));
        assert_eq!(check("1", schema), Ok(()));
        assert_eq!(check("null", schema), Ok(()));
        assert_eq!(check("[1,2]", schema), Ok(()));
        assert_eq!(check(r#"{"l":2,"k":1}"#, schema), Ok(()));
        assert_eq!(check("\"b\"", schema), at(&[], SchemaErrorKind::Enum));
        assert_eq!(check("\"A\"", schema), at(&[], SchemaErrorKind::Enum));
        assert_eq!(check("2", schema), at(&[], SchemaErrorKind::Enum));
        assert_eq!(check("1.0", schema), at(&[], SchemaErrorKind::Enum));
        assert_eq!(check("false", schema), at(&[], SchemaErrorKind::Enum));
        assert_eq!(check("[2,1]", schema), at(&[], SchemaErrorKind::Enum));
        assert_eq!(check(r#"{"k":1}"#, schema), at(&[], SchemaErrorKind::Enum));
        // The last value of the list counts too, and an empty list admits
        // nothing.
        assert_eq!(check("3", r#"{"enum":[1,2,3]}"#), Ok(()));
        assert_eq!(check("1", r#"{"enum":[]}"#), at(&[], SchemaErrorKind::Enum));
        // `type` is checked before `enum`, whatever their order in the schema.
        assert_eq!(
            check("2", r#"{"enum":[1],"type":"string"}"#),
            at(&[], SchemaErrorKind::Type("string"))
        );
        assert_eq!(
            check("2", r#"{"type":"integer","enum":[1]}"#),
            at(&[], SchemaErrorKind::Enum)
        );
    }

    // spec: none - phase plan E0, 2.2: `check_schema` for the subset type,
    // required, properties, items, enum. `required` lists names; an object
    // must have a member of each. The first missing name, in the order of the
    // list, is reported. A value that is not an object has no members to
    // miss.
    #[test]
    fn required_lists_the_members_an_object_must_have() {
        let schema = r#"{"required":["a","b"]}"#;
        assert_eq!(check(r#"{"a":1,"b":2}"#, schema), Ok(()));
        assert_eq!(check(r#"{"b":null,"c":0,"a":null}"#, schema), Ok(()));
        assert_eq!(
            check(r#"{"a":1}"#, schema),
            at(&[], SchemaErrorKind::Required("b".to_string()))
        );
        assert_eq!(
            check(r#"{"b":1}"#, schema),
            at(&[], SchemaErrorKind::Required("a".to_string()))
        );
        assert_eq!(
            check("{}", schema),
            at(&[], SchemaErrorKind::Required("a".to_string()))
        );
        assert_eq!(
            check(r#"{"A":1,"b":2}"#, schema),
            at(&[], SchemaErrorKind::Required("a".to_string()))
        );
        assert_eq!(check("{}", r#"{"required":[]}"#), Ok(()));
        assert_eq!(check("[]", schema), Ok(()));
        assert_eq!(check("\"a\"", schema), Ok(()));
        assert_eq!(
            check("[]", r#"{"required":["a"],"type":"object"}"#),
            at(&[], SchemaErrorKind::Type("object"))
        );
    }

    // spec: none - phase plan E0, 2.2: `check_schema` for the subset type,
    // required, properties, items, enum. `properties` gives a schema for the
    // member of a name; a member the object has must match the schema of its
    // name, a member it has not is not missed, and a member without a schema
    // is not looked at. The error carries the path of names to the value.
    #[test]
    fn properties_gives_each_member_its_schema() {
        let schema = r#"{"properties":{"a":{"type":"integer"},"b":{"type":"string"}}}"#;
        assert_eq!(check(r#"{"a":1,"b":"x"}"#, schema), Ok(()));
        assert_eq!(check(r#"{"b":"x","a":1,"c":[]}"#, schema), Ok(()));
        assert_eq!(check("{}", schema), Ok(()));
        assert_eq!(check(r#"{"c":null}"#, schema), Ok(()));
        assert_eq!(
            check(r#"{"a":"x","b":"x"}"#, schema),
            at(&["a"], SchemaErrorKind::Type("integer"))
        );
        assert_eq!(
            check(r#"{"a":1,"b":2}"#, schema),
            at(&["b"], SchemaErrorKind::Type("string"))
        );
        // Both are wrong: the first in the order of the schema is reported.
        assert_eq!(
            check(r#"{"b":2,"a":"x"}"#, schema),
            at(&["a"], SchemaErrorKind::Type("integer"))
        );
        assert_eq!(check("[1]", schema), Ok(()));
        assert_eq!(check("1", schema), Ok(()));
        // Nested: the path names every step.
        let nested = r#"{"properties":{"a":{"properties":{"b":{"required":["c"],"properties":{"c":{"enum":[1]}}}}}}}"#;
        assert_eq!(check(r#"{"a":{"b":{"c":1}}}"#, nested), Ok(()));
        assert_eq!(
            check(r#"{"a":{"b":{"c":2}}}"#, nested),
            at(&["a", "b", "c"], SchemaErrorKind::Enum)
        );
        assert_eq!(
            check(r#"{"a":{"b":{}}}"#, nested),
            at(&["a", "b"], SchemaErrorKind::Required("c".to_string()))
        );
        // After a member that matches, the path is that of the next one.
        assert_eq!(
            check(
                r#"{"a":{"x":1},"b":2}"#,
                r#"{"properties":{"a":{"properties":{"x":{"type":"integer"}}},"b":{"type":"string"}}}"#
            ),
            at(&["b"], SchemaErrorKind::Type("string"))
        );
        // `required` of an object is checked before the schemas of its members.
        assert_eq!(
            check(
                r#"{"a":"x"}"#,
                r#"{"properties":{"a":{"type":"integer"}},"required":["z"]}"#
            ),
            at(&[], SchemaErrorKind::Required("z".to_string()))
        );
    }

    // spec: none - phase plan E0, 2.2: `check_schema` for the subset type,
    // required, properties, items, enum. `items` gives one schema for every
    // element of an array; the error carries the index of the first element
    // that does not match. A value that is not an array has no elements.
    #[test]
    fn items_gives_every_element_its_schema() {
        let schema = r#"{"items":{"type":"integer"}}"#;
        assert_eq!(check("[]", schema), Ok(()));
        assert_eq!(check("[1]", schema), Ok(()));
        assert_eq!(check("[1,2,3]", schema), Ok(()));
        assert_eq!(
            check("[\"a\"]", schema),
            at(&["0"], SchemaErrorKind::Type("integer"))
        );
        assert_eq!(
            check("[1,2,null]", schema),
            at(&["2"], SchemaErrorKind::Type("integer"))
        );
        assert_eq!(
            check("[1,[],null]", schema),
            at(&["1"], SchemaErrorKind::Type("integer"))
        );
        assert_eq!(check("{\"a\":\"x\"}", schema), Ok(()));
        assert_eq!(check("\"x\"", schema), Ok(()));
        // Arrays of objects of arrays: every step is in the path.
        let nested = r#"{"properties":{"rows":{"items":{"required":["id"],"properties":{"tags":{"items":{"enum":["x","y"]}}}}}}}"#;
        assert_eq!(
            check(r#"{"rows":[{"id":1,"tags":["x","y"]},{"id":2}]}"#, nested),
            Ok(())
        );
        assert_eq!(
            check(r#"{"rows":[{"id":1},{"tags":[]}]}"#, nested),
            at(&["rows", "1"], SchemaErrorKind::Required("id".to_string()))
        );
        assert_eq!(
            check(
                r#"{"rows":[{"id":1,"tags":["x"]},{"id":2,"tags":["y","x","z"]}]}"#,
                nested
            ),
            at(&["rows", "1", "tags", "2"], SchemaErrorKind::Enum)
        );
        // Ten and more elements: the index is written in base 10.
        assert_eq!(
            check("[0,1,2,3,4,5,6,7,8,9,10,\"x\"]", schema),
            at(&["11"], SchemaErrorKind::Type("integer"))
        );
    }

    // spec: none - phase plan E0, 2.2: `check_schema` for the subset type,
    // required, properties, items, enum, and for nothing else: a schema that
    // uses another keyword, or one of the five with a value of the wrong
    // shape, is refused as a whole, wherever in it the fault lies and
    // whatever the document is, so that no schema is half understood. The
    // path leads to the fault in the schema.
    #[test]
    fn a_schema_outside_the_subset_is_refused() {
        fn bad(path: &[&str], why: &'static str) -> Result<(), (Vec<String>, SchemaErrorKind)> {
            at(path, SchemaErrorKind::Schema(why))
        }
        assert_eq!(check("1", "{}"), Ok(()));
        assert_eq!(check("1", "true"), bad(&[], "a schema must be an object"));
        assert_eq!(check("1", "[]"), bad(&[], "a schema must be an object"));
        assert_eq!(
            check("1", "\"integer\""),
            bad(&[], "a schema must be an object")
        );
        assert_eq!(
            check("1", r#"{"minimum":0}"#),
            bad(&["minimum"], "unknown keyword")
        );
        assert_eq!(
            check("1", r#"{"type":"integer","Type":"integer"}"#),
            bad(&["Type"], "unknown keyword")
        );
        assert_eq!(
            check("1", r#"{"type":"int"}"#),
            bad(&["type"], "unknown type name")
        );
        assert_eq!(
            check("1", r#"{"type":"Integer"}"#),
            bad(&["type"], "unknown type name")
        );
        assert_eq!(
            check("1", r#"{"type":["int"]}"#),
            bad(&["type"], "unknown type name")
        );
        assert_eq!(
            check("1", r#"{"type":["integer",1]}"#),
            bad(&["type"], "unknown type name")
        );
        assert_eq!(
            check("1", r#"{"type":[]}"#),
            bad(&["type"], "type lists no name")
        );
        assert_eq!(
            check("1", r#"{"type":["integer","null","integer"]}"#),
            bad(&["type"], "type lists a name twice")
        );
        assert_eq!(
            check("{}", r#"{"additionalProperties":true}"#),
            bad(
                &["additionalProperties"],
                "additionalProperties must be false"
            )
        );
        assert_eq!(
            check("{}", r#"{"additionalProperties":{}}"#),
            bad(
                &["additionalProperties"],
                "additionalProperties must be false"
            )
        );
        assert_eq!(
            check("1", r#"{"type":null}"#),
            bad(&["type"], "unknown type name")
        );
        assert_eq!(
            check("1", r#"{"enum":1}"#),
            bad(&["enum"], "enum must be an array")
        );
        assert_eq!(
            check("1", r#"{"enum":{}}"#),
            bad(&["enum"], "enum must be an array")
        );
        assert_eq!(
            check("{}", r#"{"required":"a"}"#),
            bad(&["required"], "required must be an array of strings")
        );
        assert_eq!(
            check("{}", r#"{"required":["a",1]}"#),
            bad(&["required"], "required must be an array of strings")
        );
        assert_eq!(
            check("{}", r#"{"properties":[]}"#),
            bad(&["properties"], "properties must be an object")
        );
        assert_eq!(
            check("{}", r#"{"properties":{"a":1}}"#),
            bad(&["properties", "a"], "a schema must be an object")
        );
        assert_eq!(
            check("[]", r#"{"items":[]}"#),
            bad(&["items"], "a schema must be an object")
        );
        // Deep in the schema, at a place the document never reaches.
        assert_eq!(
            check(
                "1",
                r#"{"properties":{"a":{"type":"object"},"b":{"items":{"properties":{"c":{"pattern":"x"}}}}}}"#
            ),
            bad(
                &["properties", "b", "items", "properties", "c", "pattern"],
                "unknown keyword"
            )
        );
        assert_eq!(
            check(
                "1",
                r#"{"items":{"type":"number"},"properties":{"a":{"enum":[]},"b":{"type":"real"}}}"#
            ),
            bad(&["properties", "b", "type"], "unknown type name")
        );
        // The schema is judged before the document.
        assert_eq!(
            check("\"x\"", r#"{"type":"integer","format":"x"}"#),
            bad(&["format"], "unknown keyword")
        );
    }

    // spec: RFC8259:2:14
    // RFC 8259, section 2 "JSON Grammar", L253-L255: "Implementations that
    // generate only objects or arrays where a JSON text is called for will be
    // interoperable in the sense that all implementations will accept these
    // as conforming JSON texts." The outputs of the tools are objects at top
    // level; the means to hold them to that is a schema whose `type` is
    // `object`, which this test shows to refuse every other kind of text
    // (the reader itself accepts them, row RFC8259:2:1). The schema of each
    // tool and the test of its output against it come with the tool.
    #[test]
    fn a_schema_of_type_object_admits_only_an_object_at_top_level() {
        let schema = r#"{"type":"object","required":["findings"],"properties":{"findings":{"type":"array","items":{"type":"object","required":["code","line"],"properties":{"code":{"type":"string"},"line":{"type":"integer"}}}}}}"#;
        assert_eq!(check(r#"{"findings":[]}"#, schema), Ok(()));
        assert_eq!(
            check(
                r#"{"findings":[{"code":"SC001","line":3},{"line":4,"code":"SC002"}]}"#,
                schema
            ),
            Ok(())
        );
        for text in [
            "[]",
            r#"[{"findings":[]}]"#,
            "\"findings\"",
            "1",
            "1.5",
            "true",
            "false",
            "null",
        ] {
            assert_eq!(
                check(text, schema),
                at(&[], SchemaErrorKind::Type("object")),
                "{text}"
            );
        }
        assert_eq!(
            check(r#"{"findings":[{"code":"SC001","line":"3"}]}"#, schema),
            at(&["findings", "0", "line"], SchemaErrorKind::Type("integer"))
        );
    }

    // spec: none - phase plan E1, S23a: the subset gains `type` as a list
    // of names, so that a member whose value may be null (an offset, an
    // object number) has a schema. The value must be of one of the kinds
    // named; the error names the list, in the order of the schema.
    #[test]
    fn type_may_list_several_names() {
        let schema = r#"{"type":["integer","null"]}"#;
        assert_eq!(check("3", schema), Ok(()));
        assert_eq!(check("null", schema), Ok(()));
        let either = SchemaErrorKind::TypeOf(vec!["integer", "null"]);
        assert_eq!(check("1.5", schema), at(&[], either.clone()));
        assert_eq!(check("\"3\"", schema), at(&[], either.clone()));
        assert_eq!(check("false", schema), at(&[], either));
        // A list of one name means that name, but is reported as a list.
        assert_eq!(check("\"x\"", r#"{"type":["string"]}"#), Ok(()));
        assert_eq!(
            check("1", r#"{"type":["string"]}"#),
            at(&[], SchemaErrorKind::TypeOf(vec!["string"]))
        );
        // Every name of the list counts, the last one too.
        let all = r#"{"type":["null","boolean","object","array","string","integer"]}"#;
        for text in ["null", "true", "{}", "[]", "\"\"", "0"] {
            assert_eq!(check(text, all), Ok(()), "{text}");
        }
        assert_eq!(
            check("0.5", all),
            at(
                &[],
                SchemaErrorKind::TypeOf(vec![
                    "null", "boolean", "object", "array", "string", "integer"
                ])
            )
        );
        // Deep in a document, the path leads to the value.
        assert_eq!(
            check(
                r#"{"a":[null,2,"x"]}"#,
                r#"{"properties":{"a":{"items":{"type":["integer","null"]}}}}"#
            ),
            at(
                &["a", "2"],
                SchemaErrorKind::TypeOf(vec!["integer", "null"])
            )
        );
    }

    // spec: none - phase plan E1, S23a: the subset gains
    // `additionalProperties`, with the one value `false`: an object may then
    // have no member whose name `properties` does not list. The error names
    // the first such member in the order of the document. It is checked
    // after `required` and before the schemas of the members.
    #[test]
    fn additional_properties_false_admits_only_the_members_named() {
        let schema =
            r#"{"properties":{"a":{"type":"integer"},"b":{}},"additionalProperties":false}"#;
        assert_eq!(check("{}", schema), Ok(()));
        assert_eq!(check(r#"{"a":1}"#, schema), Ok(()));
        assert_eq!(check(r#"{"b":"x","a":1}"#, schema), Ok(()));
        assert_eq!(
            check(r#"{"a":1,"c":2}"#, schema),
            at(&[], SchemaErrorKind::Additional("c".to_string()))
        );
        assert_eq!(
            check(r#"{"d":1,"a":1,"c":2}"#, schema),
            at(&[], SchemaErrorKind::Additional("d".to_string()))
        );
        // Names are compared exactly.
        assert_eq!(
            check(r#"{"A":1}"#, schema),
            at(&[], SchemaErrorKind::Additional("A".to_string()))
        );
        // Without `properties`, no member is allowed.
        assert_eq!(check("{}", r#"{"additionalProperties":false}"#), Ok(()));
        assert_eq!(
            check(r#"{"a":1}"#, r#"{"additionalProperties":false}"#),
            at(&[], SchemaErrorKind::Additional("a".to_string()))
        );
        // A value that is not an object has no members.
        assert_eq!(check("[1]", schema), Ok(()));
        assert_eq!(check("\"c\"", schema), Ok(()));
        // Order: `required`, then the extra member, then the members.
        let ordered = r#"{"required":["a"],"properties":{"a":{"type":"string"}},"additionalProperties":false}"#;
        assert_eq!(
            check(r#"{"z":1}"#, ordered),
            at(&[], SchemaErrorKind::Required("a".to_string()))
        );
        assert_eq!(
            check(r#"{"a":1,"z":1}"#, ordered),
            at(&[], SchemaErrorKind::Additional("z".to_string()))
        );
        assert_eq!(
            check(r#"{"a":1}"#, ordered),
            at(&["a"], SchemaErrorKind::Type("string"))
        );
        // Nested.
        assert_eq!(
            check(
                r#"{"o":{"p":1,"q":2}}"#,
                r#"{"properties":{"o":{"properties":{"p":{}},"additionalProperties":false}}}"#
            ),
            at(&["o"], SchemaErrorKind::Additional("q".to_string()))
        );
    }

    /// The places of the schema text `schema` that admit free text outside
    /// members named `document_content`, each as the keywords and names
    /// that lead to it.
    fn unmarked(schema: &str) -> Vec<Vec<String>> {
        match unmarked_free_text(&document(schema), "document_content") {
            Ok(places) => places,
            Err(error) => panic!("{schema}: {error:?}"),
        }
    }

    fn places(list: &[&[&str]]) -> Vec<Vec<String>> {
        list.iter()
            .map(|place| place.iter().map(|step| step.to_string()).collect())
            .collect()
    }

    // spec: plan:3.13:1
    // docs/plan.md, 3.13, L431: "text taken from a document is always
    // returned in fields marked as document content, never merged into
    // messages from the tool itself". The mark is a member named
    // `document_content` (E1 plan 2.9). A schema keeps every other place free
    // of document text when each value it admits there is fixed by the
    // schema: an `enum`, or a type that is no string, an object only with
    // `additionalProperties: false`, an array only with `items`. Each
    // fixture below breaks exactly one of these, and the check names the
    // place in the schema.
    #[test]
    fn unmarked_free_text_names_each_place_that_admits_text() {
        let none: Vec<Vec<String>> = Vec::new();
        let top = places(&[&[]]);
        let closed = r#"{"type":"object","additionalProperties":false,"required":["code"],"properties":{"code":{"type":"string","enum":["A","B"]},"offset":{"type":["integer","null"]},"ok":{"type":"boolean"},"rows":{"type":"array","items":{"type":"number"}}}}"#;
        assert_eq!(unmarked(closed), none);
        // No type: anything, text included.
        assert_eq!(unmarked("{}"), top);
        // A string without enum.
        assert_eq!(unmarked(r#"{"type":"string"}"#), top);
        assert_eq!(unmarked(r#"{"type":["integer","string"]}"#), top);
        // An object open to other members, whose names and values are free.
        assert_eq!(unmarked(r#"{"type":"object","properties":{}}"#), top);
        assert_eq!(
            unmarked(r#"{"type":["object","null"],"properties":{}}"#),
            top
        );
        // An array whose elements have no schema.
        assert_eq!(unmarked(r#"{"type":"array"}"#), top);
        assert_eq!(unmarked(r#"{"type":["null","array"]}"#), top);
        // `enum` fixes the value, whatever the type.
        assert_eq!(unmarked(r#"{"enum":["x",{"a":"y"}]}"#), none);
        assert_eq!(unmarked(r#"{"type":"string","enum":["x"]}"#), none);
        // Kinds that carry no text.
        for kind in ["null", "boolean", "number", "integer"] {
            let schema = format!("{{\"type\":\"{kind}\"}}");
            assert_eq!(unmarked(&schema), none, "{kind}");
        }
        // Deep places, reported in the order of the schema, with the path
        // of keywords and names that leads to them.
        let deep = r#"{"type":"object","additionalProperties":false,"properties":{"a":{"type":"string"},"b":{"type":"array","items":{"type":"object","additionalProperties":false,"properties":{"c":{},"d":{"type":"integer"},"e":{"type":"array"}}}}}}"#;
        assert_eq!(
            unmarked(deep),
            places(&[
                &["properties", "a"],
                &["properties", "b", "items", "properties", "c"],
                &["properties", "b", "items", "properties", "e"],
            ])
        );
        // A schema under a member named `document_content` may admit
        // anything, at any depth; a member of another name may not.
        let marked = r#"{"type":"object","additionalProperties":false,"properties":{"objects":{"type":"array","items":{"type":"object","additionalProperties":false,"properties":{"num":{"type":"integer"},"document_content":{}}}},"document_content":{"type":"object","properties":{"text":{"type":"string"}}},"Document_content":{"type":"string"}}}"#;
        assert_eq!(
            unmarked(marked),
            places(&[&["properties", "Document_content"]])
        );
        // The schema at the top is never under the mark.
        assert_eq!(unmarked(r#"{"type":"string"}"#), top);
    }

    // spec: none - phase plan E1, S23a: the marking check reads the schema
    // with the same rules as `check_schema`, and refuses one outside the
    // subset rather than judge it.
    #[test]
    fn unmarked_free_text_refuses_a_schema_outside_the_subset() {
        let error = unmarked_free_text(&document(r#"{"pattern":"x"}"#), "document_content");
        assert_eq!(
            error.map_err(|e| (e.path, e.kind)),
            Err((
                vec!["pattern".to_string()],
                SchemaErrorKind::Schema("unknown keyword")
            ))
        );
    }
}
