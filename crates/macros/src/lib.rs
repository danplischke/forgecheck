#![forbid(unsafe_code)]
//! Dependency-free requirement links for Rust test functions.
use proc_macro::{TokenStream, TokenTree};
use std::collections::BTreeSet;

/// Link a test to one or more stable requirement IDs. Place this before #[test].
#[proc_macro_attribute]
pub fn verifies(args: TokenStream, item: TokenStream) -> TokenStream {
    let mut ids = BTreeSet::new();
    let mut need_id = true;
    for token in args {
        match token {
            TokenTree::Literal(lit) if need_id => {
                let value = lit.to_string();
                let id = value.strip_prefix('"').and_then(|v| v.strip_suffix('"'));
                if !id.is_some_and(|id| forgecheck_core::valid_id(id) && ids.insert(id.to_owned()))
                {
                    return error();
                }
            }
            TokenTree::Punct(c) if !need_id && c.as_char() == ',' => {}
            _ => return error(),
        }
        need_id = !need_id;
    }
    if ids.is_empty()
        || !item
            .clone()
            .into_iter()
            .any(|t| matches!(t, TokenTree::Ident(i) if i.to_string()=="fn"))
    {
        return error();
    }
    item
}

fn error() -> TokenStream {
    r#"compile_error!("verifies requires a function and distinct quoted requirement IDs");"#
        .parse()
        .unwrap_or_default()
}
