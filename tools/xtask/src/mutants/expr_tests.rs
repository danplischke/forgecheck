//! The unit tests of [`super::expr`], cheap enough to run within the cap
//! of a mutant (U19-E1, U28-E1). Each one reads a body and compares every
//! place of mutants found, with the token each place is named by, against
//! what the grammar gives by hand.

use super::expr::{self, Kind, Site};
use super::schema;
use testkit::rustlex::Span;

/// `body`, a block from `{` to `}`, read; it must follow the grammar.
fn read(body: &str) -> expr::Body {
    let tokens = schema::code(body);
    expr::body(body, &tokens, 0)
        .unwrap_or_else(|error| panic!("{body}: {} at byte {}", error.message, error.at))
}

/// The places of mutants in `body`.
fn sites(body: &str) -> Vec<String> {
    read(body)
        .sites
        .iter()
        .map(|site| show(body, site))
        .collect()
}

/// The attributes in `body`, each with the code it applies to.
fn attributes(body: &str) -> Vec<String> {
    read(body)
        .attributes
        .iter()
        .map(|(attribute, target)| format!("{} -> {}", text(body, *attribute), text(body, *target)))
        .collect()
}

/// Why `body` cannot be read, and the text from where reading stopped.
fn error(body: &str) -> String {
    let tokens = schema::code(body);
    match expr::body(body, &tokens, 0) {
        Ok(found) => panic!("{body} was read: {:?}", found.sites),
        Err(error) => format!("{} @{}", error.message, body.get(error.at..).unwrap_or("?")),
    }
}

/// The binary operators found in `body`, as `lhs op rhs`.
fn binaries(body: &str) -> Vec<String> {
    sites(body)
        .into_iter()
        .filter_map(|site| site.strip_prefix("binary ").map(str::to_string))
        .collect()
}

fn text(body: &str, span: Span) -> &str {
    span.text(body).unwrap_or("?")
}

/// A place in words, ending with `@` and the token it is named by.
fn show(body: &str, site: &Site) -> String {
    let at = schema::code(body)
        .into_iter()
        .find(|token| token.span.start == site.at)
        .map_or("?", |token| text(body, token.span));
    let what = match &site.kind {
        Kind::Binary { op, lhs, rhs } => format!(
            "binary {}|{}|{}",
            text(body, *lhs),
            text(body, *op),
            text(body, *rhs)
        ),
        Kind::Assign { op, lhs, rhs } => format!(
            "assign {}|{}|{}",
            text(body, *lhs),
            text(body, *op),
            text(body, *rhs)
        ),
        Kind::Unary { op, operand } => {
            format!("unary {}|{}", text(body, *op), text(body, *operand))
        }
        Kind::Literal {
            value,
            negative,
            suffix,
        } => format!(
            "literal {} = {}{value}{suffix}",
            text(body, site.span),
            if *negative { "-" } else { "" }
        ),
        Kind::Delete => format!("delete {}", text(body, site.span)),
        Kind::Guard => format!("guard {}", text(body, site.span)),
        Kind::Arm => format!("arm [{}]", text(body, site.span)),
        Kind::Path {
            segments,
            borrowed,
            indexed,
        } => format!(
            "path {} = {}{}{}",
            text(body, site.span),
            segments.join("::"),
            if *borrowed { " borrowed" } else { "" },
            if *indexed { " indexed" } else { "" }
        ),
    };
    format!("{what} @{at}")
}

// ---- integer and keyword ----------------------------------------------

// spec: none - phase plan E0, 6.10, table "Mutators", row `literal`; the
// value of an integer literal after Rust Reference,
// `[lex.token.literal.int.syntax]` (cited in `expr.rs`): the prefixes `0x`,
// `0o` and `0b` choose the radix, `_` separates digits, and a suffix
// follows the digits.
#[test]
fn an_integer_is_read_in_its_radix_with_its_suffix() {
    assert_eq!(expr::integer("0xFF"), Some((255, "")));
    assert_eq!(expr::integer("0x1F"), Some((31, "")));
    assert_eq!(expr::integer("0o17"), Some((15, "")));
    assert_eq!(expr::integer("0b101"), Some((5, "")));
    assert_eq!(expr::integer("1_000u8"), Some((1000, "u8")));
    assert_eq!(expr::integer("7"), Some((7, "")));
    assert_eq!(expr::integer("0b1_1i64"), Some((3, "i64")));
    // No digit after the prefix, and a value no `u128` holds.
    assert_eq!(expr::integer("0x"), None);
    assert_eq!(
        expr::integer("340282366920938463463374607431768211456"),
        None
    );
}

// spec: none - Rust Reference, `[lex.keywords]` (cited in `expr.rs`): the
// strict keywords never name a path segment, except `self`, `Self`,
// `super` and `crate`; `true` and `false` are literals.
#[test]
fn the_strict_keywords_are_keywords_and_path_words_are_not() {
    for word in [
        "as", "async", "await", "break", "const", "continue", "dyn", "else", "enum", "extern",
        "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub",
        "ref", "return", "static", "struct", "trait", "type", "unsafe", "use", "where", "while",
        "yield",
    ] {
        assert!(expr::keyword(word), "{word}");
    }
    for word in [
        "self", "Self", "super", "crate", "true", "false", "x", "union", "_",
    ] {
        assert!(!expr::keyword(word), "{word}");
    }
}

// ---- operators and precedence -----------------------------------------

// spec: none - phase plan E0, 6.10, "Where nothing is mutated":
// "precedence climbing over the Reference's chapter "Expressions", with
// its precedence table"; each operator binds tighter than the one below
// it in the table, and operators of one level associate to the left.
#[test]
fn each_level_of_the_precedence_table_binds_tighter_than_the_one_below() {
    let pairs = [
        ("||", "&&"),
        ("&&", "=="),
        ("==", "|"),
        ("|", "^"),
        ("^", "&"),
        ("&", "<<"),
        ("<<", "+"),
        ("+", "*"),
    ];
    for (low, high) in pairs {
        assert_eq!(
            binaries(&format!("{{ a {low} b {high} c; }}")),
            [
                format!("b|{high}|c @{high}"),
                format!("a|{low}|b {high} c @{low}")
            ],
            "{low} {high}"
        );
        assert_eq!(
            binaries(&format!("{{ a {high} b {low} c; }}")),
            [
                format!("a|{high}|b @{high}"),
                format!("a {high} b|{low}|c @{low}")
            ],
            "{high} {low}"
        );
    }
    // `>>` shares the level of `<<`, so the two associate to the left.
    assert_eq!(
        binaries("{ a << b >> c; }"),
        ["a|<<|b @<<", "a << b|>>|c @>>"]
    );
    assert_eq!(binaries("{ a - b - c; }"), ["a|-|b @-", "a - b|-|c @-"]);
}

// spec: none - phase plan E0, 6.10, "Where nothing is mutated": "types
// (after `:` in bindings and parameters, after `->` and `as` ...)"; `as`
// binds tighter than `*`, and a range's operands are read but `..` itself
// is no operator of the table "Mutators".
#[test]
fn as_binds_tighter_than_a_product_and_ranges_bind_loosest() {
    assert_eq!(binaries("{ a * b as u8; }"), ["a|*|b as u8 @*"]);
    assert_eq!(binaries("{ a as u8 * b; }"), ["a as u8|*|b @*"]);
    assert_eq!(
        sites("{ f(x as u8); }"),
        ["path f = f @f", "path x = x @x", "delete f(x as u8); @f"]
    );
    // `||` binds tighter than `..` on either side, and inside a range's
    // end only what binds tighter than `..` is read.
    assert_eq!(binaries("{ f(a .. b || c); }"), ["b||||c @||"]);
    assert_eq!(binaries("{ f(a || b .. c); }"), ["a||||b @||"]);
    assert_eq!(binaries("{ f(..a || b); }"), ["a||||b @||"]);
    // An assignment to a range takes the range whole, from either end.
    assert_eq!(
        sites("{ ..a = b; }"),
        ["path a = a @a", "path b = b @b", "delete ..a = b; @.."]
    );
    assert_eq!(
        sites("{ a.. = b; }"),
        ["path a = a @a", "path b = b @b", "delete a.. = b; @a"]
    );
}

// spec: none - phase plan E0, 6.10, table "Mutators", row `assign`
// (`op=`), and row `delete` (an assignment statement); a plain `=` is no
// place of `assign`, and assignment associates to the right.
#[test]
fn assignments_take_their_right_side_whole() {
    assert_eq!(
        sites("{ x += 1; }"),
        [
            "path x = x @x",
            "literal 1 = 1 @1",
            "assign x|+=|1 @+=",
            "delete x += 1; @x"
        ]
    );
    assert_eq!(
        sites("{ x = 1; }"),
        ["path x = x @x", "literal 1 = 1 @1", "delete x = 1; @x"]
    );
    assert_eq!(
        sites("{ a = b += c; }"),
        [
            "path a = a @a",
            "path b = b @b",
            "path c = c @c",
            "assign b|+=|c @+=",
            "delete a = b += c; @a"
        ]
    );
    assert_eq!(
        sites("{ a += b -= c; }"),
        [
            "path a = a @a",
            "path b = b @b",
            "path c = c @c",
            "assign b|-=|c @-=",
            "assign a|+=|b -= c @+=",
            "delete a += b -= c; @a"
        ]
    );
}

// spec: none - phase plan E0, 6.10, table "Mutators", rows `unary` and
// `literal`: a minus directly before an integer literal is part of the
// literal's place.
#[test]
fn a_minus_before_a_literal_joins_it() {
    assert_eq!(sites("{ -1; }"), ["literal -1 = -1 @-", "unary -|1 @-"]);
    assert_eq!(sites("{ !x; }"), ["path x = x @x", "unary !|x @!"]);
    assert_eq!(
        sites("{ -0x10u8; }"),
        ["literal -0x10u8 = -16u8 @-", "unary -|0x10u8 @-"]
    );
    // `1f32` is a float without a point, and `!1` is no negation.
    assert_eq!(sites("{ -1f32; }"), ["unary -|1f32 @-"]);
    assert_eq!(sites("{ !1; }"), ["literal 1 = 1 @1", "unary !|1 @!"]);
}

// spec: none - phase plan E0, 6.10, table "Mutators", row `constant`: the
// span of a path takes in a `&` directly before it, but not `&mut`,
// `&raw const` or `&&`.
#[test]
fn a_shared_borrow_joins_the_path_it_borrows() {
    assert_eq!(
        sites("{ f(&x); }"),
        [
            "path f = f @f",
            "path &x = x borrowed @x",
            "delete f(&x); @f"
        ]
    );
    assert_eq!(
        sites("{ f(&mut x); }"),
        ["path f = f @f", "path x = x @x", "delete f(&mut x); @f"]
    );
    assert_eq!(
        sites("{ f(&raw const x); }"),
        [
            "path f = f @f",
            "path x = x @x",
            "delete f(&raw const x); @f"
        ]
    );
    assert_eq!(
        sites("{ f(&&x); }"),
        ["path f = f @f", "path x = x @x", "delete f(&&x); @f"]
    );
    // `raw` alone is a name.
    assert_eq!(
        sites("{ f(&raw); }"),
        [
            "path f = f @f",
            "path &raw = raw borrowed @raw",
            "delete f(&raw); @f"
        ]
    );
    // A borrow of a call borrows no path.
    assert_eq!(
        sites("{ f(&g(x)); }"),
        [
            "path f = f @f",
            "path g = g @g",
            "path x = x @x",
            "delete f(&g(x)); @f"
        ]
    );
    assert_eq!(
        sites("{ *x = 1; }"),
        ["path x = x @x", "literal 1 = 1 @1", "delete *x = 1; @*"]
    );
}

// spec: none - phase plan E0, 6.10, "Where nothing is mutated":
// "expressions nested too deeply" is the parser's own limit (plan 3.1,
// "Hostile input never ... exhausts" the stack): 256 levels are read, one
// more is refused, whether the levels are operators or groups.
#[test]
fn nesting_is_read_to_its_limit_and_refused_beyond() {
    let nots = |n: usize| format!("{{ {}x; }}", "!".repeat(n));
    assert_eq!(sites(&nots(254)).len(), 255);
    assert_eq!(
        error(&nots(255)),
        "expressions nested too deeply, found `x` @x; }"
    );
    // Groups: each costs an expression and its operand; a range with no
    // end is an expression that reads no operand.
    let groups =
        |n: usize, inner: &str| format!("{{ !{}{inner}{}; }}", "(".repeat(n), ")".repeat(n));
    assert_eq!(
        sites(&groups(127, "..")),
        ["unary !|".to_string() + &"(".repeat(127) + ".." + &")".repeat(127) + " @!"]
    );
    assert_eq!(
        error(&groups(127, "x")),
        format!(
            "expressions nested too deeply, found `x` @x{}; }}",
            ")".repeat(127)
        )
    );
    // The depth is given back after each expression.
    let many = format!("{{ {} }}", "x; ".repeat(300));
    assert_eq!(sites(&many).len(), 300);
}

// ---- statements ---------------------------------------------------------

// spec: none - phase plan E0, 6.10, table "Mutators", row `delete`: an
// expression statement that is a call, a method call or an assignment,
// with its `;`; nothing else is deleted.
#[test]
fn only_calls_and_assignments_are_deleted() {
    assert_eq!(sites("{ x.f(); }"), ["path x = x @x", "delete x.f(); @x"]);
    assert_eq!(sites("{ x.f; }"), ["path x = x @x"]);
    assert_eq!(sites("{ f()?; }"), ["path f = f @f"]);
    assert_eq!(sites("{ f().x; }"), ["path f = f @f"]);
    assert_eq!(sites("{ f().0; }"), ["path f = f @f"]);
    assert_eq!(sites("{ f()[0]; }"), ["path f = f @f", "literal 0 = 0 @0"]);
    assert_eq!(
        sites("{ x.f::<u8>(); }"),
        ["path x = x @x", "delete x.f::<u8>(); @x"]
    );
    assert_eq!(binaries("{ a.b + c; }"), ["a.b|+|c @+"]);
    assert_eq!(binaries("{ a.0 + c; }"), ["a.0|+|c @+"]);
    // A tail expression needs no `;` and is not deleted.
    assert_eq!(sites("{ f() }"), ["path f = f @f"]);
    assert_eq!(error("{ x y }"), "expected `;` or `}`, found `y` @y }");
}

// spec: none - phase plan E0, 6.10, table "Mutators", row `constant`: an
// indexed path is marked, so that the constant's mutants keep the type.
#[test]
fn an_indexed_path_is_marked() {
    assert_eq!(
        sites("{ A[0]; }"),
        ["path A = A indexed @A", "literal 0 = 0 @0"]
    );
    assert_eq!(
        sites("{ f(A[i]); }"),
        [
            "path f = f @f",
            "path A = A indexed @A",
            "path i = i @i",
            "delete f(A[i]); @f"
        ]
    );
}

// spec: none - phase plan E0, 6.10, "Where nothing is mutated": "array
// lengths"; the elements of an array are expressions.
#[test]
fn array_elements_are_read_and_lengths_are_not() {
    assert_eq!(
        sites("{ f([1, 2,]); }"),
        [
            "path f = f @f",
            "literal 1 = 1 @1",
            "literal 2 = 2 @2",
            "delete f([1, 2,]); @f"
        ]
    );
    assert_eq!(sites("{ f([]); }"), ["path f = f @f", "delete f([]); @f"]);
    assert_eq!(
        sites("{ f([x; 3]); }"),
        ["path f = f @f", "path x = x @x", "delete f([x; 3]); @f"]
    );
    assert_eq!(
        sites("{ f([x; N + 1], 2); }"),
        [
            "path f = f @f",
            "path x = x @x",
            "literal 2 = 2 @2",
            "delete f([x; N + 1], 2); @f"
        ]
    );
}

// spec: none - phase plan E0, 6.10, "Where nothing is mutated": "`let x;`
// without initialiser in the same function" is not deleted when assigned.
#[test]
fn an_assignment_to_a_late_local_is_not_deleted() {
    assert_eq!(
        sites("{ let x; x = f(); }"),
        ["path x = x @x", "path f = f @f"]
    );
    assert_eq!(
        sites("{ ; let mut x; x = f(); }"),
        ["path x = x @x", "path f = f @f"]
    );
    // Other patterns declare no late local.
    assert_eq!(
        sites("{ ; let ref x; x = f(); }"),
        ["path x = x @x", "path f = f @f", "delete x = f(); @x"]
    );
    assert_eq!(
        sites("{ let x = 1; x = f(); }"),
        [
            "literal 1 = 1 @1",
            "path x = x @x",
            "path f = f @f",
            "delete x = f(); @x"
        ]
    );
    // An assignment to a field of it is deleted.
    assert_eq!(
        sites("{ let x; x.y = f(); }"),
        ["path x = x @x", "path f = f @f", "delete x.y = f(); @x"]
    );
    // A path of two segments is not the local.
    assert_eq!(
        sites("{ let x; x::y = f(); }"),
        [
            "path x::y = x::y @x",
            "path f = f @f",
            "delete x::y = f(); @x"
        ]
    );
}

// spec: none - phase plan E0, 6.10, "Where nothing is mutated": "types
// (after `:` in bindings ...)" and "patterns (... `let`, `let … else` ...)":
// the type and the pattern of a `let` are skipped, its value is read.
#[test]
fn the_type_of_a_let_is_skipped() {
    for ty in [
        "&'a mut [u8]",
        "&&u8",
        "*const u8",
        "(u8, u16)",
        "!",
        "_",
        "<T as U>::V",
        "<<T as A>::B as C>::D",
        "<T>::V::<u8>::W",
        "fn(u8) -> u8",
        "unsafe extern \"C\" fn(u8) -> u8",
        "extern fn()",
        "for<'a> fn(&'a u8)",
        "impl ?Sized + 'a + (A) + for<'b> B",
        "&dyn Fn(u8) -> u8",
        "::a::B",
        "Vec::<u8>",
        "a::B<u8>::C",
        "A + Send",
        "word![]",
        "word!()",
        "a::word! { x > 1 }",
        "&word![a + b]",
        "Vec<word![]>",
    ] {
        assert_eq!(
            sites(&format!("{{ let x: {ty} = 1; }}")),
            ["literal 1 = 1 @1"],
            "{ty}"
        );
    }
    assert_eq!(
        sites("{ let Some(x) = f() else { return; }; }"),
        ["path f = f @f"]
    );
    assert_eq!(
        error("{ let x }"),
        "expected one of [\":\", \"=\", \";\"], found `}` @}"
    );
    assert_eq!(
        error("{ let x: fn = 1; }"),
        "expected `(`, found `=` @= 1; }"
    );
    assert_eq!(
        error("{ let x: <T>::; }"),
        "expected a path segment, found `;` @; }"
    );
    assert_eq!(
        error("{ let x: a:: = 1; }"),
        "expected `;`, found `::` @:: = 1; }"
    );
    assert_eq!(
        error("{ let x: a! = 1; }"),
        "expected `;`, found `!` @! = 1; }"
    );
    assert_eq!(sites("{ x as word![] > y; }").len(), 3);
    // Generic arguments after a qualified path need no turbofish in a type.
    for ty in [
        "<T as U>::V<'b>",
        "*const <T as U<T>>::V<'b>",
        "<T>::V<u8>::W",
    ] {
        assert_eq!(sites(&format!("{{ x as {ty} > y; }}")).len(), 3, "{ty}");
        assert_eq!(sites(&format!("{{ let x: {ty} = 1; }}")).len(), 1, "{ty}");
    }
    assert_eq!(
        error("{ let x: 1 = 1; }"),
        "expected a type, found `1` @1 = 1; }"
    );
}

// spec: none - phase plan E0, 6.10, "Where nothing is mutated":
// "attributes"; each outer attribute is kept with the code it applies to,
// and inner attributes are skipped.
#[test]
fn attributes_are_kept_with_their_code() {
    assert_eq!(attributes("{ #[a] f(); }"), ["#[a] -> f();"]);
    assert_eq!(sites("{ #[a] f(); }"), ["path f = f @f", "delete f(); @f"]);
    assert_eq!(attributes("{ f(#[a] x); }"), ["#[a] -> x"]);
    assert_eq!(attributes("{ S { #[a] x: 1 }; }"), ["#[a] -> x: 1"]);
    assert_eq!(
        attributes("{ match x { #[a] 1 => b, _ => c } }"),
        ["#[a] -> 1 => b,"]
    );
    assert_eq!(attributes("{ #[a] loop { }; }"), ["#[a] -> loop { };"]);
    assert_eq!(attributes("{ #[a] use x; }"), ["#[a] -> use x;"]);
    assert_eq!(attributes("{ #[a] mod m {}; }"), ["#[a] -> mod m {};"]);
    assert_eq!(attributes("{ #![a] f(); }"), Vec::<String>::new());
    assert_eq!(
        sites("{ #![a(b)] f(); }"),
        ["path f = f @f", "delete f(); @f"]
    );
    let text = "fn f() { #![a(b)] g(); }";
    let tokens = schema::code(text);
    let found = expr::body(text, &tokens, 4).unwrap();
    assert_eq!(
        found
            .sites
            .iter()
            .map(|site| show(text, site))
            .collect::<Vec<_>>(),
        ["path g = g @g", "delete g(); @g"]
    );
    // A macro followed by an operator is no inner attribute.
    assert_eq!(binaries("{ m![1] + f(); }"), ["m![1]|+|f() @+"]);
    assert_eq!(
        sites("{ x = [1]; }"),
        ["path x = x @x", "literal 1 = 1 @1", "delete x = [1]; @x"]
    );
}

// spec: none - phase plan E0, 6.10, "Where nothing is mutated": "macro
// invocations (the tokens of `name!(..)` are not parsed ...)"; a macro
// with braces ends its statement without `;`.
#[test]
fn macro_tokens_are_not_read() {
    assert_eq!(sites("{ m!(a + 1); }"), Vec::<String>::new());
    assert_eq!(sites("{ m!{x} f(); }"), ["path f = f @f", "delete f(); @f"]);
    assert_eq!(sites("{ m![x] }"), Vec::<String>::new());
    assert_eq!(
        sites("{ a + (b); }"),
        ["path a = a @a", "path b = b @b", "binary a|+|(b) @+"]
    );
    assert_eq!(
        error("{ m!(x) f(); }"),
        "expected `;` or `}`, found `f` @f(); }"
    );
    assert_eq!(
        error("{ m!(a"),
        "expected the end of a group, found the end of the text @"
    );
}

// spec: none - phase plan E0, 6.10, "Where nothing is mutated": a method
// call is a call and deleted as a statement; a field is not, and the `(`
// that follows it begins no arguments.
#[test]
fn a_method_call_is_a_call_and_a_field_is_not() {
    assert_eq!(
        sites("{ a.b::<u8>(1); }"),
        [
            "path a = a @a",
            "literal 1 = 1 @1",
            "delete a.b::<u8>(1); @a"
        ]
    );
    assert_eq!(binaries("{ f(a.b - (1)); }"), ["a.b|-|(1) @-"]);
}

// spec: none - phase plan E0, 6.10, table "Mutators", row `constant`:
// "A path expression of identifiers only"; a qualified path, a path with
// generic arguments or a leading `::` is none.
#[test]
fn only_plain_paths_are_places() {
    assert_eq!(sites("{ <T as U>::f(); }"), ["delete <T as U>::f(); @<"]);
    assert_eq!(sites("{ ::a::b(); }"), ["delete ::a::b(); @::"]);
    assert_eq!(
        sites("{ f(a::<u8>::B); }"),
        ["path f = f @f", "delete f(a::<u8>::B); @f"]
    );
    assert_eq!(
        sites("{ f(self::A, crate::b::C); }"),
        [
            "path f = f @f",
            "path self::A = self::A @self",
            "path crate::b::C = crate::b::C @crate",
            "delete f(self::A, crate::b::C); @f"
        ]
    );
    assert_eq!(
        sites("{ union::f(); }"),
        [
            "path union::f = union::f @union",
            "delete union::f(); @union"
        ]
    );
    assert_eq!(
        sites("{ macro_rules; }"),
        ["path macro_rules = macro_rules @macro_rules"]
    );
    assert_eq!(
        error("{ f(dyn); }"),
        "expected an expression, found `dyn` @dyn); }"
    );
    assert_eq!(error("{ a::; }"), "expected a path segment, found `;` @; }");
}

// spec: none - phase plan E0, 6.10, "Where nothing is mutated": generic
// arguments ("inside `<..>` of a path") are skipped, `<<` and `>>` counted
// as two angles each.
#[test]
fn generic_arguments_are_skipped_whole() {
    assert_eq!(
        sites("{ f::<<T as A>::B>(); }"),
        ["delete f::<<T as A>::B>(); @f"]
    );
    assert_eq!(
        sites("{ <<T as A>::B as C>::f(); }"),
        ["delete <<T as A>::B as C>::f(); @<<"]
    );
    assert_eq!(sites("{ f::<A<B<C>>>(); }"), ["delete f::<A<B<C>>>(); @f"]);
    assert_eq!(
        sites("{ let x: Vec::<<T as A>::B> = 1; }"),
        ["literal 1 = 1 @1"]
    );
    assert_eq!(
        sites("{ let x: <T as A>::B::<<U as C>::D> = 1; }"),
        ["literal 1 = 1 @1"]
    );
    assert_eq!(sites("{ f::<A<B> >(); }"), ["delete f::<A<B> >(); @f"]);
    assert_eq!(
        sites("{ f::<Vec<u8>>(1); }"),
        ["literal 1 = 1 @1", "delete f::<Vec<u8>>(1); @f"]
    );
    assert_eq!(sites("{ a::<b>> }"), Vec::<String>::new());
    assert_eq!(error("{ f::<a; }"), "expected `>`, found `;` @; }");
    assert_eq!(
        error("{ f::<a"),
        "expected `>`, found the end of the text @"
    );
}

// spec: none - phase plan E0, 6.10, "Where nothing is mutated": the
// struct literal's fields are expressions; "its rule that a struct literal
// is not allowed in the condition of `if`, `while` and `match`".
#[test]
fn struct_fields_are_read() {
    assert_eq!(
        sites("{ f(S { a: 1, b, 0: c, ..d }); }"),
        [
            "path f = f @f",
            "literal 1 = 1 @1",
            "path c = c @c",
            "path d = d @d",
            "delete f(S { a: 1, b, 0: c, ..d }); @f"
        ]
    );
    assert_eq!(
        sites("{ f(S {}); }"),
        ["path f = f @f", "delete f(S {}); @f"]
    );
    assert_eq!(
        sites("{ f(S { a, .. }); }"),
        ["path f = f @f", "delete f(S { a, .. }); @f"]
    );
    assert_eq!(
        sites("{ if a == S { } }"),
        ["path a = a @a", "path S = S @S", "binary a|==|S @=="]
    );
}

// spec: none - phase plan E0, 6.10, "Where nothing is mutated":
// "parameters of functions and closures"; a closure's body is read.
#[test]
fn closure_bodies_are_read() {
    assert_eq!(binaries("{ f(|a| a + 1); }"), ["a|+|1 @+"]);
    assert_eq!(
        sites("{ f(|| -> u8 { 1 }); }"),
        [
            "path f = f @f",
            "literal 1 = 1 @1",
            "delete f(|| -> u8 { 1 }); @f"
        ]
    );
    assert_eq!(
        sites("{ f(move |x| x = 2); }"),
        [
            "path f = f @f",
            "path x = x @x",
            "literal 2 = 2 @2",
            "delete f(move |x| x = 2); @f"
        ]
    );
    assert_eq!(
        sites("{ f(async { g() }); }"),
        [
            "path f = f @f",
            "path g = g @g",
            "delete f(async { g() }); @f"
        ]
    );
    assert_eq!(
        sites("{ f(async move { g() }); }"),
        [
            "path f = f @f",
            "path g = g @g",
            "delete f(async move { g() }); @f"
        ]
    );
    assert_eq!(
        sites("{ f(async || 1); }"),
        [
            "path f = f @f",
            "literal 1 = 1 @1",
            "delete f(async || 1); @f"
        ]
    );
}

// spec: none - phase plan E0, 6.10, "Where nothing is mutated": "`unsafe`
// blocks", array lengths and const contexts yield no place.
#[test]
fn unsafe_and_const_blocks_are_silent() {
    assert_eq!(
        sites("{ unsafe { f(1); } g(); }"),
        ["path g = g @g", "delete g(); @g"]
    );
    assert_eq!(
        sites("{ const { 1 }.f(); }"),
        ["delete const { 1 }.f(); @const"]
    );
}

// spec: none - phase plan E0, 6.10, "Where nothing is mutated": "its rule
// that a block-like expression statement ends at its `}`".
#[test]
fn a_block_like_statement_ends_at_its_brace() {
    assert_eq!(
        sites("{ if a { } else if b { } else { } f(); }"),
        [
            "path a = a @a",
            "path b = b @b",
            "path f = f @f",
            "delete f(); @f"
        ]
    );
    assert_eq!(
        sites("{ 'a: loop { break 'a; } f(); }"),
        ["path f = f @f", "delete f(); @f"]
    );
    assert_eq!(sites("{ loop { break 1; } }"), ["literal 1 = 1 @1"]);
    assert_eq!(sites("{ loop { continue; } }"), Vec::<String>::new());
    assert_eq!(
        sites("{ while x { } for a in b { } f(); }"),
        [
            "path x = x @x",
            "path b = b @b",
            "path f = f @f",
            "delete f(); @f"
        ]
    );
    assert_eq!(
        sites("{ match x { _ => y }.z += 1; }"),
        [
            "path x = x @x",
            "path y = y @y",
            "literal 1 = 1 @1",
            "assign match x { _ => y }.z|+=|1 @+=",
            "delete match x { _ => y }.z += 1; @match"
        ]
    );
    assert_eq!(
        sites("{ return -1; }"),
        ["literal -1 = -1 @-", "unary -|1 @-"]
    );
    assert_eq!(sites("{ return { 1 }; }"), ["literal 1 = 1 @1"]);
    assert_eq!(sites("{ return; }"), Vec::<String>::new());
    // A name followed by `:` is no label.
    assert_eq!(error("{ a: b; }"), "expected `;` or `}`, found `:` @: b; }");
}

// spec: none - phase plan E0, 6.10, "Where nothing is mutated": "items"
// nested in a body are skipped; what they hold is never mutated.
#[test]
fn nested_items_are_skipped() {
    for item in [
        "fn g() { 1 }",
        "pub fn g() { 1 }",
        "pub(crate) fn g() { 1 }",
        "pub(in self) fn g() { 1 }",
        "unsafe fn g() { 1 }",
        "async fn g() { 1 }",
        "extern \"C\" fn g() { 1 }",
        "extern crate a;",
        "extern \"C\" { fn g(); }",
        "use a::b;",
        "type T = [u8; 2];",
        "static X: u8 = 1;",
        "static mut X: u8 = 1;",
        "const C: u8 = { 1 } + 2;",
        "const _: () = ();",
        "const fn g() { 1 }",
        "struct S { a: u8 }",
        "struct S(u8);",
        "union U { a: u8 }",
        "macro_rules! m { () => { 1 } }",
        "impl S { fn g() { 1 } }",
    ] {
        assert_eq!(
            sites(&format!("{{ {item} f(); }}")),
            ["path f = f @f", "delete f(); @f"],
            "{item}"
        );
    }
    assert_eq!(
        error("{ static || 1; }"),
        "expected an expression, found `static` @static || 1; }"
    );
    assert_eq!(
        error("{ fn g }"),
        "expected the end of an item, found `}` @}"
    );
    assert_eq!(
        error("{ fn g"),
        "expected the end of an item, found the end of the text @"
    );
}

// ---- conditions and match -----------------------------------------------

// spec: none - phase plan E0, 6.10, "Where nothing is mutated": "the `&&`
// that joins the conditions of a `let` chain ... the scrutinees `x` and `y`
// are mutated as expressions, the patterns are not".
#[test]
fn a_let_chain_has_no_operator_between_its_conditions() {
    assert_eq!(
        sites("{ if a && b { } }"),
        ["path a = a @a", "path b = b @b", "binary a|&&|b @&&"]
    );
    assert_eq!(
        sites("{ if let x = a == b && c { } }"),
        [
            "path a = a @a",
            "path b = b @b",
            "binary a|==|b @==",
            "path c = c @c"
        ]
    );
    assert_eq!(
        sites("{ if f({ 1 }) && let x = y { } }"),
        ["path f = f @f", "literal 1 = 1 @1", "path y = y @y"]
    );
    assert_eq!(
        sites("{ if f(|| { 1 }) && let x = y { } }"),
        ["path f = f @f", "literal 1 = 1 @1", "path y = y @y"]
    );
    assert_eq!(
        sites("{ if f(a) && let x = y { } }"),
        ["path f = f @f", "path a = a @a", "path y = y @y"]
    );
    // A `let` in a closure inside the condition makes no chain.
    assert_eq!(
        sites("{ if f(|| { let z = 1; z }) && b { } }"),
        [
            "path f = f @f",
            "literal 1 = 1 @1",
            "path z = z @z",
            "path b = b @b",
            "binary f(|| { let z = 1; z })|&&|b @&&"
        ]
    );
    // A `let` after the block belongs to the next statement.
    assert_eq!(
        sites("{ if a || b { } let x = 1; }"),
        [
            "path a = a @a",
            "path b = b @b",
            "binary a||||b @||",
            "literal 1 = 1 @1"
        ]
    );
    assert_eq!(
        sites("{ while let Some(x) = y.next() { } }"),
        ["path y = y @y"]
    );
    assert_eq!(error("{ if a"), "expected `{`, found the end of the text @");
    assert_eq!(error("{ if a) {} }"), "expected `{`, found `)` @) {} }");
}

// spec: none - phase plan E0, 6.10, table "Mutators", rows `guard` and
// `arm`: every guard is a place; the arms are places only in a `match`
// with a lone `_ =>` arm, whose own deletion would not compile.
#[test]
fn guards_and_arms_of_a_match() {
    assert_eq!(
        sites("{ match x { 1 => a, 2 if c => b, _ => d } }"),
        [
            "path x = x @x",
            "path a = a @a",
            "path c = c @c",
            "guard c @c",
            "path b = b @b",
            "path d = d @d",
            "arm [] @1",
            "arm [c] @2"
        ]
    );
    assert_eq!(
        sites("{ match x { 1 => a, _ | _ => b } }"),
        ["path x = x @x", "path a = a @a", "path b = b @b"]
    );
    assert_eq!(
        sites("{ match x { 1 => a, _ if c => b } }"),
        [
            "path x = x @x",
            "path a = a @a",
            "path c = c @c",
            "guard c @c",
            "path b = b @b"
        ]
    );
    assert_eq!(
        sites("{ match x { } f(); }"),
        ["path x = x @x", "path f = f @f", "delete f(); @f"]
    );
    assert_eq!(
        sites("{ match x { 1 => a } f(); }"),
        [
            "path x = x @x",
            "path a = a @a",
            "path f = f @f",
            "delete f(); @f"
        ]
    );
    assert_eq!(
        sites("{ match x { _ => 1 } f(); }"),
        [
            "path x = x @x",
            "literal 1 = 1 @1",
            "path f = f @f",
            "delete f(); @f"
        ]
    );
    assert_eq!(
        sites("{ match x { 1 => { a } 2 => if b { }.c(), _ => d = 1 } }"),
        [
            "path x = x @x",
            "path a = a @a",
            "path b = b @b",
            "path d = d @d",
            "literal 1 = 1 @1",
            "arm [] @1",
            "arm [] @2"
        ]
    );
    assert_eq!(
        sites("{ match x { #![a] _ => unsafe { match y { 1 => z, _ => w } } } }"),
        ["path x = x @x"]
    );
    assert_eq!(
        error("{ match x { 1 => a b } }"),
        "expected `,` or `}`, found `b` @b } }"
    );
}
