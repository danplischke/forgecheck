//! The unit tests of [`super::constant`], cheap enough to run within the
//! cap of a mutant (U19-E1, U28-E1). Each reads a file and compares the
//! items found, their variants and their spans against what the Rust
//! grammar and phase plan E0, 6.10, "Constants", give by hand.

use super::constant::{self, Item, Scope};
use super::schema;
use testkit::rustlex::{self, Span, Token};

/// The bodies of the inherent `impl` blocks of `text`, each written
/// `impl S {`, by the byte of their `{`, which is all `items` compares.
fn inherent(text: &str) -> Vec<Span> {
    text.match_indices("impl S {")
        .map(|(at, found)| {
            let start = at + found.len() - 1;
            Span {
                start,
                end: start + 1,
            }
        })
        .collect()
}

fn read(text: &str) -> (Vec<Token>, Vec<Item>) {
    let tokens = schema::code(text);
    let modules: Vec<Span> = rustlex::items(text)
        .unwrap_or_else(|error| panic!("{text}: {error}"))
        .modules
        .iter()
        .map(|module| module.body)
        .collect();
    let items = constant::items(text, &tokens, &modules, &inherent(text));
    for item in &items {
        assert!(matches!(
            schema::word(text, &tokens, item.keyword),
            "const" | "static"
        ));
        assert_eq!(schema::word(text, &tokens, item.semi), ";");
        assert_eq!(item.name_span.text(text), Some(item.name.as_str()));
    }
    (tokens, items)
}

/// Each item of `text`: where it stands, its `#[cfg(..)]` attributes, its
/// text, and whether its type is an array.
fn shapes(text: &str) -> Vec<String> {
    let (tokens, items) = read(text);
    items
        .iter()
        .map(|item| {
            let mut head = match item.scope {
                Scope::Module(None) => "top".to_string(),
                Scope::Module(Some(index)) => format!("mod {index}"),
                Scope::Impl(_) => "impl".to_string(),
            };
            for &(first, last) in &item.cfgs {
                head.push(' ');
                head.push_str(&constant::flat(text, &tokens, first, last, &[]));
            }
            let array = if item.array { " array" } else { "" };
            format!("{head} | {}{array}", item.span.text(text).unwrap_or("?"))
        })
        .collect()
}

/// The variants of the items of `text`: what each changes, the token it is
/// named by, and its edits.
fn variants(text: &str) -> Vec<String> {
    let (tokens, items) = read(text);
    items
        .iter()
        .flat_map(|item| &item.variants)
        .map(|variant| {
            let at = tokens
                .iter()
                .find(|token| token.span.start == variant.at)
                .and_then(|token| token.span.text(text))
                .unwrap_or("?");
            let edits: Vec<String> = variant
                .edits
                .iter()
                .map(|(span, new)| format!("{}->{new}", span.text(text).unwrap_or("?")))
                .collect();
            format!("{} @{at} [{}]", variant.what, edits.join(", "))
        })
        .collect()
}

/// The literals of the items of `text` that variants change, in order.
fn literals(text: &str) -> Vec<String> {
    let (_, items) = read(text);
    let mut found: Vec<String> = Vec::new();
    for variant in items.iter().flat_map(|item| &item.variants) {
        for (span, _) in &variant.edits {
            let old = span.text(text).unwrap_or("?").to_string();
            if !found.contains(&old) {
                found.push(old);
            }
        }
    }
    found
}

// spec: none - phase plan E0, 6.10, "Constants": "Only items whose written
// type is an integer type, or an array or a reference to a slice of an
// integer type, are mutated".
#[test]
fn only_integers_arrays_and_slices_of_them_are_mutated() {
    assert_eq!(shapes("const A: u8 = 1;"), ["top | const A: u8 = 1;"]);
    assert_eq!(
        shapes("const A: [u8; 2] = [1, 2];"),
        ["top | const A: [u8; 2] = [1, 2]; array"]
    );
    assert_eq!(
        shapes("const A: &[u8] = &[1, 2];"),
        ["top | const A: &[u8] = &[1, 2];"]
    );
    assert_eq!(
        shapes("static A: &'static [i64] = &[1, 2];"),
        ["top | static A: &'static [i64] = &[1, 2];"]
    );
    for ty in ["Foo", "[Foo; 2]", "&[Foo]", "&'static [Foo]", "&u8"] {
        assert_eq!(
            shapes(&format!("const A: {ty} = f(1, 2);")),
            Vec::<String>::new(),
            "{ty}"
        );
    }
}

// spec: none - phase plan E0, 6.10, "Constants": items in a module or an
// inherent `impl`; "Trait associated constants are not mutated", nor
// `static mut`, local items or items without a name.
#[test]
fn items_stand_in_a_module_or_an_inherent_impl() {
    let text = "const A: u8 = 1;\n\
                mod m { const B: u8 = 2; }\n\
                impl S { const C: u8 = 3; }\n\
                impl T for S { const D: u8 = 4; }\n\
                trait T { const E: u8 = 5; }\n\
                fn f() { const F: u8 = 6; }\n";
    assert_eq!(
        shapes(text),
        [
            "top | const A: u8 = 1;",
            "mod 0 | const B: u8 = 2;",
            "impl | const C: u8 = 3;"
        ]
    );
    assert_eq!(shapes("const _: u8 = 1;"), Vec::<String>::new());
    assert_eq!(shapes("static mut M: u8 = 1;"), Vec::<String>::new());
    assert_eq!(
        shapes("static P: *const u8 = 0 as *const u8;"),
        Vec::<String>::new()
    );
}

// spec: none - phase plan E0, 6.10, "Constants": the sibling item copies
// the original from its first outer attribute, and its `#[cfg(..)]`
// attributes in their order; Rust Reference, `[vis.syntax]`.
#[test]
fn an_item_begins_at_its_attributes_and_visibility() {
    assert_eq!(
        shapes("const B: u8 = 2;\npub(crate) const A: u8 = 1;"),
        [
            "top | const B: u8 = 2;",
            "top | pub(crate) const A: u8 = 1;"
        ]
    );
    assert_eq!(
        shapes("#[a] pub(crate) const A: u8 = 1;"),
        ["top | #[a] pub(crate) const A: u8 = 1;"]
    );
    assert_eq!(
        shapes("#[cfg(a)] #[doc(hidden)] #[cfg(b)] pub const A: u8 = 1;"),
        ["top #[cfg(a)] #[cfg(b)] | #[cfg(a)] #[doc(hidden)] #[cfg(b)] pub const A: u8 = 1;"]
    );
    assert_eq!(
        shapes("#![a]\nconst A: u8 = 1;"),
        ["top | const A: u8 = 1;"]
    );
}

// spec: none - phase plan E0, 6.10, "Constants": an item whose value is
// missing is not mutated, and no later item lends it one.
#[test]
fn an_item_without_a_value_is_none() {
    assert_eq!(
        shapes("impl S { const A: u8 } const B: u8 = 2;"),
        ["top | const B: u8 = 2;"]
    );
    assert_eq!(shapes("const A: u8;"), Vec::<String>::new());
}

// spec: none - phase plan E0, 6.10, "Constants": "for an item that holds
// one integer literal, the three variants of `literal`"; "Rules of
// `literal`".
#[test]
fn one_literal_gets_the_variants_of_literal() {
    assert_eq!(
        variants("const A: u8 = 5;"),
        [
            "replace 5 with 6 in A @5 [5->6]",
            "replace 5 with 4 in A @5 [5->4]",
            "replace 5 with 0 in A @5 [5->0]"
        ]
    );
    assert_eq!(
        variants("const A: i8 = -1;"),
        [
            "replace -1 with 0 in A @- [-1->0]",
            "replace -1 with -2 in A @- [-1->-2]"
        ]
    );
}

// spec: none - phase plan E0, 6.10, "Constants", and "Rules of `literal`":
// array lengths are const contexts, "tuple indices and field numbers
// (`x.0`) are not literals", and the tokens of macro invocations and
// generic arguments are not read; a minus after a value is binary.
#[test]
fn literals_of_the_value_only_are_entries() {
    for (value, expected) in [
        ("m!(1) + 2", vec!["2"]),
        ("!1", vec!["1"]),
        ("f::<3>(4)", vec!["4"]),
        ("m::B + 1", vec!["1"]),
        ("T.0 + 1", vec!["1"]),
        ("{ let x = 1; x + 2 }", vec!["1", "2"]),
        ("(1) - 2", vec!["1", "2"]),
        ("X - 2", vec!["2"]),
        ("1 - -2", vec!["1", "-2"]),
    ] {
        assert_eq!(
            literals(&format!("const A: i8 = {value};")),
            expected,
            "{value}"
        );
    }
    for (value, expected) in [
        ("[1; 3]", vec!["1"]),
        ("[(1); 3]", vec!["1"]),
        ("[T.f(1); 3]", vec!["1"]),
        ("[m!(1); 3]", vec![]),
    ] {
        assert_eq!(
            literals(&format!("const A: [u8; 3] = {value};")),
            expected,
            "{value}"
        );
    }
}

// spec: none - phase plan E0, 6.10, "Constants": "for a table of two to
// eight literals, `n ^ 1` in one entry, one mutant per entry", inside the
// range of the type.
#[test]
fn a_small_table_flips_one_entry_at_a_time() {
    assert_eq!(
        variants("const A: [u8; 3] = [254, 0, 255];"),
        [
            "replace 254 with 255 in A @254 [254->255]",
            "replace 0 with 1 in A @0 [0->1]",
            "replace 255 with 254 in A @255 [255->254]"
        ]
    );
    assert_eq!(
        variants("const A: [i8; 4] = [-1, -2, -128, 127];"),
        [
            "replace -1 with 0 in A @- [-1->0]",
            "replace -2 with -3 in A @- [-2->-3]",
            "replace 127 with 126 in A @127 [127->126]"
        ]
    );
    assert_eq!(
        variants("const A: [u8; 8] = [0, 1, 2, 3, 4, 5, 6, 7];"),
        [
            "replace 0 with 1 in A @0 [0->1]",
            "replace 1 with 0 in A @1 [1->0]",
            "replace 2 with 3 in A @2 [2->3]",
            "replace 3 with 2 in A @3 [3->2]",
            "replace 4 with 5 in A @4 [4->5]",
            "replace 5 with 4 in A @5 [5->4]",
            "replace 6 with 7 in A @6 [6->7]",
            "replace 7 with 6 in A @7 [7->6]"
        ]
    );
}

// spec: none - phase plan E0, 6.10, "Constants": "for a larger table,
// `n ^ 1` in every entry at once, one mutant for the table".
#[test]
fn a_large_table_flips_every_entry_at_once() {
    assert_eq!(
        variants("const A: [u8; 9] = [0, 1, 2, 3, 4, 5, 6, 7, 255];"),
        ["replace each entry n with n ^ 1 in A @A \
             [0->1, 1->0, 2->3, 3->2, 4->5, 5->4, 6->7, 7->6, 255->254]"]
    );
}

// spec: none - phase plan E0, 6.10, "Constants": "not in a function that
// declares a local item or binding of the same name"; an import declares
// the name up to its `;`, a binding does not.
#[test]
fn a_declaration_is_an_item_or_an_import_of_the_name() {
    let declares = |text: &str, start: usize, end: usize| {
        let tokens = schema::code(text);
        constant::declares(text, &tokens, Span { start, end }, "B")
    };
    let whole = |text: &str| declares(text, 0, text.len());
    assert!(whole("fn f() { use a::B; }"));
    assert!(whole("fn f() { const B: u8 = 1; }"));
    assert!(!whole("fn f() { let B = 1; }"));
    assert!(!whole("fn f() { use a::C; B }"));
    let text = "x; use a::B;";
    assert!(declares(text, text.find("use").unwrap_or(0), text.len()));
    assert!(!declares(text, 0, text.find('B').unwrap_or(0)));
}

// spec: none - phase plan E0, 6.10, "Constants": the sibling item is
// written on one line; plain space between tokens is kept, a line break
// or a comment becomes one space.
#[test]
fn flat_keeps_plain_space_and_drops_breaks_and_comments() {
    let text = "a  +\tb\n c /* x */ d";
    let tokens = schema::code(text);
    assert_eq!(
        constant::flat(text, &tokens, 0, tokens.len() - 1, &[]),
        "a  +\tb c d"
    );
}
