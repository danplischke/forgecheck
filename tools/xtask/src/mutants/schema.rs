//! Mutant schemata: the rewriting of one source file into its copy, in
//! which every mutant is compiled in behind a switch read at run time.
//! Phase plan E0, 6.10, "The switch", "Mutators" and "Where nothing is
//! mutated". The method is that of Untch, Offutt and Harrold, "Mutation
//! Analysis Using Mutant Schemata", ISSTA 1993; the grammar is the Rust
//! Reference's (see [`super::expr`]). Nothing here is derived from another
//! mutation tool.

use super::constant::{self, Item, Scope};
use super::exclude::Exclusions;
use super::expr::{self, Kind, Site};
use super::source::Source;
use std::collections::{BTreeMap, BTreeSet};
use testkit::rustlex::{self, Span, Token, TokenKind};

/// The kind of a mutant, by the table "Mutators" of plan 6.10.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Genre {
    /// `a OP b` with another operator.
    Binary,
    /// `a OP= b` with another operator.
    Assign,
    /// `!a` or `-a` without the operator.
    Unary,
    /// An integer literal with another value.
    Literal,
    /// A use of a `const` or `static` item with another value.
    Constant,
    /// A function that returns a fixed value at once.
    Value,
    /// An expression statement left out.
    Delete,
    /// A `match` arm that no longer matches.
    Arm,
    /// A `match` guard replaced by `true` or `false`.
    Guard,
}

impl Genre {
    /// The name in the report.
    pub fn name(self) -> &'static str {
        match self {
            Genre::Binary => "binary",
            Genre::Assign => "assign",
            Genre::Unary => "unary",
            Genre::Literal => "literal",
            Genre::Constant => "constant",
            Genre::Value => "value",
            Genre::Delete => "delete",
            Genre::Arm => "arm",
            Genre::Guard => "guard",
        }
    }
}

/// One mutant of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mutant {
    /// The number local to the file, from 0 in source order.
    pub local: u32,
    /// The genre.
    pub genre: Genre,
    /// The 1-based line of the place in the original text.
    pub line: usize,
    /// The 1-based column of the place, counted in characters.
    pub column: usize,
    /// What changes, for example `replace < with <= in over`.
    pub what: String,
    /// Whether the place lies under a `cfg` predicate whose value on H is
    /// not known here (plan 6.10: such unreached mutants are counted under
    /// `cfg`).
    pub cfg: bool,
    /// For the genre `constant`: whether the item also has uses that keep
    /// the original value (plan 6.10, `mixed`).
    pub mixed: bool,
    /// The text that only this mutant adds, in the copy; `None` when it
    /// adds none (a deleted statement, a switched-off arm).
    pub text: Option<Span>,
    /// The whole place of the mutant, the `if` that holds every variant of
    /// it, in the copy.
    pub site: Span,
}

/// What the crate of a file tells the rewriting of the file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Crate {
    /// The types declared in the crate with `Default` derived or
    /// implemented, by name.
    pub defaults: BTreeSet<String>,
    /// Whether the crate root has `#![no_std]`.
    pub no_std: bool,
    /// Whether the crate root has `extern crate alloc`.
    pub alloc: bool,
    /// The type aliases declared in the crate, as [`aliases`] reads them.
    pub aliases: Vec<Alias>,
}

/// A type alias, `type NAME<PARAMS> = BODY;`, outside a trait.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alias {
    /// Its name.
    pub name: String,
    /// The names of its type and `const` parameters, in order.
    pub params: Vec<String>,
    /// The text of the type it names.
    pub body: String,
}

/// The type aliases that `text` declares outside a trait and an `impl`
/// block (whose `type` items are associated types, not aliases).
pub fn aliases(text: &str) -> Vec<Alias> {
    let tokens = code(text);
    let word = |at: usize| word(text, &tokens, at);
    let start = |at: usize| tokens.get(at).map_or(text.len(), |token| token.span.start);
    let mut skipped: Vec<Span> = impls(text, &tokens)
        .iter()
        .map(|block| block.body)
        .collect();
    for at in 0..tokens.len() {
        if word(at) == "trait"
            && let Some(open) = (at..tokens.len()).find(|&next| matches!(word(next), "{" | ";"))
            && word(open) == "{"
            && let Some(end) = close(text, &tokens, open)
        {
            skipped.push(Span {
                start: start(open),
                end: start(end),
            });
        }
    }
    let mut found = Vec::new();
    for at in 0..tokens.len() {
        let place = Span {
            start: start(at),
            end: start(at),
        };
        if word(at) != "type" || skipped.iter().any(|block| within(place, *block)) {
            continue;
        }
        let name = word(at + 1).to_string();
        let mut params = Vec::new();
        let mut next = at + 2;
        if word(next) == "<" {
            // Each parameter's name opens it; bounds and defaults after
            // `:` or `=` are skipped up to the `,` or `>` at depth one.
            let mut depth = 0usize;
            let mut opens = true;
            loop {
                match word(next) {
                    "" => break,
                    "<" | "(" | "[" => depth += 1,
                    close @ (">" | ">>" | ")" | "]") => {
                        depth = depth.saturating_sub(if close == ">>" { 2 } else { 1 });
                        // The search for the `=` starts at this `>`.
                        if depth == 0 {
                            break;
                        }
                    }
                    "," if depth == 1 => {
                        opens = true;
                        next += 1;
                        continue;
                    }
                    // Never a parameter's name, at any depth.
                    "const" => {}
                    param if depth == 1 && opens => {
                        if !param.starts_with('\'') {
                            params.push(param.to_string());
                        }
                        opens = false;
                    }
                    _ => {}
                }
                next += 1;
            }
        }
        let Some(equals) = (next..tokens.len()).find(|&at| matches!(word(at), "=" | ";")) else {
            continue;
        };
        // The `;` that ends the item, not one of an array type `[T; N]`.
        let mut depth = 0usize;
        let Some(end) = (equals..tokens.len()).find(|&at| match word(at) {
            "[" | "(" | "<" => {
                depth += 1;
                false
            }
            close @ (">" | ">>" | ")" | "]") => {
                depth = depth.saturating_sub(if close == ">>" { 2 } else { 1 });
                false
            }
            word => word == ";" && depth == 0,
        }) else {
            continue;
        };
        if word(equals) != "=" || end == equals + 1 {
            continue;
        }
        let body = text
            .get(start(equals + 1)..start(end))
            .unwrap_or_default()
            .trim()
            .to_string();
        found.push(Alias { name, params, body });
    }
    found
}

/// The copy of a file and its mutants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rewrite {
    /// The rewritten text.
    pub text: String,
    /// The mutants, by local number; a mutant written back is left out
    /// and its number is not given to another.
    pub mutants: Vec<Mutant>,
    /// The number of mutants of the file, those written back included:
    /// the size of its bitset (plan 6.10, "The switch").
    pub count: u32,
    /// Per `const` or `static` item of the file, in the order of
    /// [`Analysis::exports`]' `item`, the local numbers of its mutants
    /// that are not written back.
    pub ids: Vec<Vec<u32>>,
}

/// Where the path of a read or a `use` declaration that its file cannot
/// resolve begins (plan 6.10, as built in A19a sub-step 3c, (2)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Base {
    /// At the crate root.
    Crate,
    /// So many steps up from the module of the file: 0 is the file's own.
    Up(usize),
}

/// A path that its file alone cannot resolve, in the form relative to the
/// file (plan 6.10, as built in A19a sub-step 3c, (2)).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outward {
    /// Where it begins.
    pub base: Base,
    /// The modules from there, then the name of the item.
    pub segments: Vec<String>,
    /// The last name as written: where a `use` renames the item, the new
    /// name; for a `use` declaration, the name before `as`.
    pub last: String,
}

/// A `const` or `static` item at module level, which reads in other files
/// may name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Export {
    /// Its index among the items of the file, as in [`Rewrite::ids`] and
    /// [`Link::Own`].
    pub item: usize,
    /// Its name.
    pub name: String,
    /// The inline modules around it, outermost first.
    pub module: Vec<String>,
    /// Whether its written type is an array.
    pub array: bool,
}

/// What an outward read of a file names, as the files of its crates say
/// (plan 6.10, as built in A19a sub-step 3c, (3) and (4)).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    /// An item of the same file, `item` as in [`Export::item`], with the
    /// absolute path of its module written before the sibling's name.
    Own {
        /// The item.
        item: usize,
        /// The path of its module, ending in `::`.
        prefix: String,
    },
    /// An item of another file.
    Other(Target),
}

/// An item of another file that a read names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The absolute path of the module of its file, ending in `::`: where
    /// its `__m` stands.
    pub switch: String,
    /// The absolute path of its own module, ending in `::`.
    pub module: String,
    /// Its name.
    pub name: String,
    /// Whether its written type is an array.
    pub array: bool,
    /// The local numbers of its mutants that are not written back; none
    /// leaves the read as it is.
    pub ids: Vec<u32>,
}

/// What the other files of its crates tell the writing of a file (plan
/// 6.10, as built in A19a sub-step 3c).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Links {
    /// By index into [`Analysis::outward`], what a read names; a read
    /// that is not here stays as it is.
    pub reads: BTreeMap<usize, Link>,
    /// By item, the reads of it rewritten in other files.
    pub elsewhere: BTreeMap<usize, usize>,
    /// The items that other files use in ways that keep the original
    /// value.
    pub mixed: BTreeSet<usize>,
}

/// Rewrites `text`, a source file of a crate described by `krate`, leaving
/// alone what `exclusions` names, with no other file to link its reads
/// to; for tests.
///
/// # Errors
///
/// As [`analyse`].
#[cfg(test)]
pub fn rewrite(text: &str, krate: &Crate, exclusions: &Exclusions) -> Result<Rewrite, String> {
    rewrite_without(text, krate, exclusions, &BTreeSet::new())
}

/// As [`rewrite`], with the mutants of the local numbers `removed` written
/// back as the original text (plan 6.10, "The build loop").
///
/// # Errors
///
/// As [`analyse`].
#[cfg(test)]
pub fn rewrite_without(
    text: &str,
    krate: &Crate,
    exclusions: &Exclusions,
    removed: &BTreeSet<u32>,
) -> Result<Rewrite, String> {
    Ok(analyse(text, krate, exclusions)?.write(removed, &Links::default()))
}

/// A file read for its mutants, before the files of its crates say what
/// its outward reads name.
#[derive(Debug)]
pub struct Analysis<'t> {
    text: &'t str,
    source: Source<'t>,
    tokens: Vec<Token>,
    constants: Vec<Item>,
    /// The inline module names around each item of `constants` at module
    /// level; `None` for one in an `impl`.
    modules: Vec<Option<Vec<String>>>,
    /// The body of each inline module, and whether it is test code.
    blocks: Vec<(Span, bool)>,
    regions: Vec<(Span, Option<bool>)>,
    nodes: Vec<Node>,
    outward: Vec<Outward>,
    imports: Vec<Outward>,
}

/// Reads `text`, a source file of a crate described by `krate`, leaving
/// alone what `exclusions` names.
///
/// # Errors
///
/// The line and column of code the parser of expressions cannot read, and
/// why: a defect of the parser or a file that does not compile.
pub fn analyse<'t>(
    text: &'t str,
    krate: &Crate,
    exclusions: &Exclusions,
) -> Result<Analysis<'t>, String> {
    let source = Source::parse(text)?;
    let items = rustlex::items(text).map_err(|error| format!("the {error}"))?;
    let tokens = code(text);
    let macros = macros(text, &tokens);
    let impls = impls(text, &tokens);
    let mut regions = item_cfgs(text, &tokens);
    let bodies: Vec<Span> = items.modules.iter().map(|module| module.body).collect();
    let inherent: Vec<Span> = impls
        .iter()
        .filter(|block| block.implements.is_none())
        .map(|block| block.body)
        .collect();
    let mut constants = constant::items(text, &tokens, &bodies, &inherent);
    constants.retain(|item| {
        !source.in_test(item.span.start) && !macros.iter().any(|region| within(item.span, *region))
    });
    let inline = |module: Option<usize>| inline(&items.modules, module);
    let imports = imports(text, &items, &source, &macros);
    let mut outward = Vec::new();
    let mut nodes = Vec::new();
    for function in &items.functions {
        let Some(body) = function.body else { continue };
        if source.in_test(function.span.start) || macros.iter().any(|region| within(body, *region))
        {
            continue;
        }
        let Some(open) = index(&tokens, body.start) else {
            continue;
        };
        let Some(signature) = signature(text, &tokens, &function.attributes, function.span, open)
        else {
            continue;
        };
        if unmutated(&signature.qualifiers) {
            continue;
        }
        let block = impls
            .iter()
            // mutant-equivalent: (`<` to `<=`, `<=` to `<` only) a body inside
            // an impl starts after the `{` of the impl and ends before its `}`.
            .rfind(|block| block.body.start < body.start && body.end <= block.body.end);
        let implements = block.and_then(|block| block.implements.as_deref());
        if exclusions.function(function.name)
            || implements.is_some_and(|name| exclusions.trait_impl(name))
        {
            continue;
        }
        let found = expr::body(text, &tokens, open).map_err(|error| {
            format!(
                "{}:{}: {}",
                source.line(error.at),
                source.column(error.at),
                error.message
            )
        })?;
        for (attribute, target) in found.attributes {
            if let Some(value) = cfg(text, attribute) {
                regions.push((target, value));
            }
        }
        let name = function.name.to_string();
        if !signature.qualifiers.contains(&"async") {
            let ty = signature
                .returns
                .map(|span| span.text(text).unwrap_or_default());
            let with = values(
                ty.unwrap_or(""),
                block.and_then(|block| block.self_ty.as_deref()),
                krate,
            );
            if !with.is_empty() {
                let at = inner_attributes_end(text, &tokens, open);
                nodes.push(Node {
                    span: Span { start: at, end: at },
                    at: signature.name,
                    edit: Edit::Value {
                        ty: ty.filter(|ty| *ty != "()").map(str::to_string),
                        with,
                    },
                    function: name.clone(),
                    cfg: false,
                });
            }
        }
        let module = inline(function.module);
        let in_scope: Vec<&(Option<usize>, String, Outward)> = imports
            .iter()
            .filter(|(at, _, _)| *at == function.module)
            .collect();
        for site in found.sites {
            let Kind::Path {
                segments,
                borrowed,
                indexed,
            } = site.kind.clone()
            else {
                if let Some(node) = Node::of(text, site, &name) {
                    nodes.push(node);
                }
                continue;
            };
            // Plan 6.10: not in a function, or a function around it,
            // that declares a local item of the name the path begins or
            // ends with.
            let shadowed = |own: &str| {
                items.functions.iter().any(|outer| {
                    within(function.span, outer.span)
                        && constant::declares(text, &tokens, outer.span, own)
                })
            };
            let edit = if let Some((item, prefix)) = named(
                &constants,
                &segments,
                function.module,
                &items.modules,
                block.map(|block| block.body),
            ) {
                if shadowed(segments.last().map_or("", String::as_str)) {
                    continue;
                }
                Edit::Read {
                    item,
                    borrowed,
                    indexed,
                    prefix,
                }
            } else {
                let Some(form) = form(&segments, &module, &in_scope) else {
                    continue;
                };
                let first = segments.first().map_or("", String::as_str);
                let relative = !matches!(first, "crate" | "self" | "super");
                if relative && (shadowed(first) || shadowed(&form.last)) {
                    continue;
                }
                outward.push(form);
                Edit::Outward {
                    index: outward.len() - 1,
                    borrowed,
                    indexed,
                }
            };
            nodes.push(Node {
                span: site.span,
                at: site.at,
                edit,
                function: name.clone(),
                cfg: false,
            });
        }
    }
    nodes.retain_mut(|node| {
        let mut known = true;
        for (region, value) in &regions {
            if within(node.span, *region) {
                match value {
                    Some(false) => return false,
                    Some(true) => {}
                    None => known = false,
                }
            }
        }
        // mutant-equivalent: not equivalent, but out of reach of the cap:
        // `tests::a_cfg_of_unknown_value_marks_its_mutants` fails on the
        // deletion of this line and of its `!` (checked by hand,
        // 2026-12-15), and the cheaper covering tests fill the 0.2 s of CPU
        // a mutant may spend (user's decision of 2026-12-11).
        node.cfg = !known;
        true
    });
    // The outward reads that are left, numbered again in order.
    let mut kept = Vec::new();
    for node in &mut nodes {
        let Edit::Outward { index, .. } = &mut node.edit else {
            continue;
        };
        if let Some(form) = outward.get(*index) {
            kept.push(form.clone());
            *index = kept.len() - 1;
        }
    }
    let modules = constants
        .iter()
        .map(|item| match item.scope {
            Scope::Module(module) => Some(inline(module)),
            Scope::Impl(_) => None,
        })
        .collect();
    Ok(Analysis {
        text,
        source,
        tokens,
        constants,
        modules,
        blocks: items
            .modules
            .iter()
            .map(|module| (module.body, module.cfg_test))
            .collect(),
        regions,
        nodes,
        outward: kept,
        imports: imports.into_iter().map(|(_, _, form)| form).collect(),
    })
}
impl<'t> Analysis<'t> {
    /// The reads that the file alone cannot resolve, in the order of the
    /// text; [`Links::reads`] refers to them by index.
    pub fn outward(&self) -> &[Outward] {
        &self.outward
    }

    /// The paths of the `use` declarations of the file's modules (not of
    /// functions, not globs, not in test code or macros).
    pub fn imports(&self) -> &[Outward] {
        &self.imports
    }

    /// The items at module level, which reads in other files may name.
    pub fn exports(&self) -> Vec<Export> {
        self.constants
            .iter()
            .zip(&self.modules)
            .enumerate()
            .filter_map(|(item, (found, module))| {
                Some(Export {
                    item,
                    name: found.name.clone(),
                    module: module.clone()?,
                    array: found.array,
                })
            })
            .collect()
    }

    /// The number of tokens of each of `names` in the file, comments and
    /// strings left out.
    pub fn count(&self, names: &BTreeSet<String>) -> BTreeMap<String, usize> {
        words(self.text, &self.tokens, names)
    }

    /// The copy, with the mutants of the local numbers `removed` written
    /// back as the original text and the outward reads as `links` says.
    pub fn write(&self, removed: &BTreeSet<u32>, links: &Links) -> Rewrite {
        let (text, tokens, constants) = (self.text, &self.tokens, &self.constants);
        let mut nodes: Vec<Node> = Vec::with_capacity(self.nodes.len());
        for node in &self.nodes {
            let Edit::Outward {
                index,
                borrowed,
                indexed,
            } = node.edit
            else {
                nodes.push(node.clone());
                continue;
            };
            let edit = match links.reads.get(&index) {
                Some(Link::Own { item, prefix }) => Edit::Read {
                    item: *item,
                    borrowed,
                    indexed,
                    prefix: prefix.clone(),
                },
                Some(Link::Other(target)) if !target.ids.is_empty() => Edit::Remote {
                    target: target.clone(),
                    borrowed,
                    indexed,
                },
                _ => continue,
            };
            nodes.push(Node {
                edit,
                ..node.clone()
            });
        }
        let mut mutated = vec![false; constants.len()];
        for (index, item) in constants.iter().enumerate() {
            let reads: Vec<&Node> = nodes
                .iter()
                .filter(|node| matches!(node.edit, Edit::Read { item, .. } if item == index))
                .collect();
            let elsewhere = links.elsewhere.get(&index).copied().unwrap_or(0);
            // Plan 6.10: no mutant for an item used only where its uses keep
            // the original value; `mixed` when it has such uses besides.
            let Some(cfg) = item_cfg(item.span, &self.regions) else {
                continue;
            };
            if reads.is_empty() && elsewhere == 0 {
                continue;
            }
            // The reads that name the item by its own name (a `use` may
            // rename it).
            let by_name = reads
                .iter()
                .filter(|node| {
                    node.span.text(text).is_some_and(|path| {
                        path.rsplit(|c: char| !(c.is_alphanumeric() || c == '_'))
                            .next()
                            == Some(item.name.as_str())
                    })
                })
                .count();
            // mutant-equivalent: (`0` to `1`) the first token of a file opens
            // an item or an attribute and is never the name of a constant.
            let named = (0..tokens.len())
                .filter(|&at| word(text, tokens, at) == item.name)
                .count();
            if let Some(flag) = mutated.get_mut(index) {
                *flag = true;
            }
            nodes.push(Node {
                span: Span {
                    start: item.span.end,
                    end: item.span.end,
                },
                at: item.name_span.start,
                edit: Edit::Constant {
                    item: index,
                    mixed: named > by_name + 1 || links.mixed.contains(&index),
                },
                function: String::new(),
                cfg,
            });
        }
        // Uses of an item that gets no mutant stay as they are.
        nodes.retain(|node| match node.edit {
            Edit::Read { item, .. } => mutated.get(item).copied().unwrap_or(false),
            _ => true,
        });
        for &(body, cfg_test) in &self.blocks {
            // A read into another file calls that file's `__m` by path.
            let switched = |node: &Node| {
                within(node.span, body)
                    && !matches!(node.edit, Edit::Constant { .. } | Edit::Remote { .. })
            };
            if cfg_test || !nodes.iter().any(switched) {
                continue;
            }
            let Some(open) = index(tokens, body.start) else {
                continue;
            };
            let at = inner_attributes_end(text, tokens, open);
            nodes.push(Node {
                span: Span { start: at, end: at },
                at,
                edit: Edit::Use,
                function: String::new(),
                cfg: false,
            });
        }
        nodes.sort_by_key(|node| {
            (
                node.span.start,
                std::cmp::Reverse(node.span.end),
                node.edit.rank(),
            )
        });
        let children = tree(&nodes);
        let mut writer = Writer {
            text,
            tokens,
            source: &self.source,
            nodes: &nodes,
            children: &children,
            constants,
            removed,
            ids: Vec::new(),
            assigned: vec![Vec::new(); constants.len()],
            // mutant-equivalent: (any) the capacity is a hint; the text written
            // is the same whatever it is.
            out: String::with_capacity(text.len() * 2),
            mutants: Vec::new(),
            next: 0,
        };
        writer.all();
        // The numbers of the items are known after one pass; a use written
        // before its item needs them, so the text is written again with them.
        if nodes
            .iter()
            .any(|node| matches!(node.edit, Edit::Constant { .. }))
        {
            let ids = std::mem::take(&mut writer.assigned);
            writer = Writer {
                ids,
                assigned: vec![Vec::new(); constants.len()],
                out: String::with_capacity(writer.out.len()),
                mutants: Vec::new(),
                next: 0,
                ..writer
            };
            writer.all();
        }
        Rewrite {
            text: writer.out,
            mutants: writer.mutants,
            count: writer.next,
            ids: writer.assigned,
        }
    }
}

/// The names of the inline modules around `module` (an index into
/// `modules`), outermost first.
fn inline(modules: &[rustlex::Module<'_>], module: Option<usize>) -> Vec<String> {
    let mut names = Vec::new();
    let mut at = module;
    while let Some(found) = at.and_then(|index| modules.get(index)) {
        names.push(found.name.to_string());
        at = found.parent;
    }
    // mutant-equivalent: not equivalent, but out of reach of the cap:
    // `tests::an_item_read_only_elsewhere_gets_mutants` fails on the
    // deletion (checked by hand, 2026-12-15), and the cheaper covering tests
    // fill the 0.2 s of CPU a mutant may spend (user's decision of
    // 2026-12-11).
    names.reverse();
    names
}

/// The number of tokens of each of `names` in `text`, comments and
/// strings left out.
pub fn count(text: &str, names: &BTreeSet<String>) -> BTreeMap<String, usize> {
    words(text, &code(text), names)
}

/// The number of tokens of each of `names` among `tokens` of `text`.
fn words(text: &str, tokens: &[Token], names: &BTreeSet<String>) -> BTreeMap<String, usize> {
    let mut found = BTreeMap::new();
    for token in tokens {
        let word = token.span.text(text).unwrap_or_default();
        if token.kind == TokenKind::Ident && names.contains(word) {
            *found.entry(word.to_string()).or_insert(0) += 1;
        }
    }
    found
}

/// The `use` declarations of the modules of a file, by the inline module
/// they stand in (`None` for the top of the file): the name they bring in
/// and the path in the form relative to the file. Not those in functions,
/// macros or test code, not globs, not `_`, not `::`-rooted paths; a file
/// whose `use` declarations cannot be read has none.
fn imports(
    text: &str,
    items: &rustlex::Items<'_>,
    source: &Source<'_>,
    macros: &[Span],
) -> Vec<(Option<usize>, String, Outward)> {
    let mut found = Vec::new();
    for path in rustlex::use_paths(text).unwrap_or_default() {
        if path.glob
            || path.global
            || source.in_test(path.decl.start)
            || items
                .functions
                .iter()
                .any(|function| within(path.decl, function.span))
            || macros.iter().any(|region| within(path.decl, *region))
        {
            continue;
        }
        let Some(&last) = path.segments.last() else {
            continue;
        };
        let name = path.alias.unwrap_or(last);
        if name == "_" {
            continue;
        }
        let module = items
            .modules
            .iter()
            .enumerate()
            .filter(|(_, module)| within(path.decl, module.body))
            .max_by_key(|(_, module)| module.body.start)
            .map(|(index, _)| index);
        let segments: Vec<String> = path
            .segments
            .iter()
            .map(|segment| segment.to_string())
            .collect();
        if let Some(form) = form(&segments, &inline(&items.modules, module), &[]) {
            found.push((module, name.to_string(), form));
        }
    }
    found
}

/// The form of the path `segments`, read in the inline modules `module`
/// with the `use` declarations `imports` of that module in scope (plan
/// 6.10, as built in A19a sub-step 3c, (2)); `None` for `Self::…` and for
/// a single name that no `use` brings in.
fn form(
    segments: &[String],
    module: &[String],
    imports: &[&(Option<usize>, String, Outward)],
) -> Option<Outward> {
    let (first, rest) = segments.split_first()?;
    let last = segments.last()?.clone();
    let within = |rest: &[String]| {
        let mut path = module.to_vec();
        path.extend_from_slice(rest);
        path
    };
    let (base, path) = match first.as_str() {
        "crate" => (Base::Crate, rest.to_vec()),
        "self" => (Base::Up(0), within(rest)),
        "super" => {
            let steps = segments
                .iter()
                .take_while(|segment| *segment == "super")
                .count();
            let rest = segments.get(steps..)?;
            match module.len().checked_sub(steps) {
                Some(kept) => {
                    let mut path = module.get(..kept)?.to_vec();
                    path.extend_from_slice(rest);
                    (Base::Up(0), path)
                }
                None => (Base::Up(steps - module.len()), rest.to_vec()),
            }
        }
        "Self" => return None,
        _ => match imports.iter().find(|(_, name, _)| name == first) {
            Some((_, _, import)) => {
                let mut path = import.segments.clone();
                path.extend_from_slice(rest);
                (import.base, path)
            }
            None if rest.is_empty() => return None,
            None => (Base::Up(0), within(segments)),
        },
    };
    if path.is_empty() {
        return None;
    }
    Some(Outward {
        base,
        segments: path,
        last,
    })
}

/// The item of `constants` that the path `segments` certainly names in a
/// function of the inline module `module` (an index into `modules`) whose
/// innermost `impl` has the body `block`, and the path written before the
/// name (plan 6.10: `NAME`, `self::NAME`, `super::NAME`, `Self::NAME`).
fn named(
    constants: &[Item],
    segments: &[String],
    module: Option<usize>,
    modules: &[rustlex::Module<'_>],
    block: Option<Span>,
) -> Option<(usize, String)> {
    let (name, path) = segments.split_last()?;
    let scope = match path {
        // mutant-equivalent: (arm) without it the empty path takes the `super`
        // arm with no step, which names the same module.
        [] => Scope::Module(module),
        [one] if one == "self" => Scope::Module(module),
        [one] if one == "Self" => Scope::Impl(block?),
        path if path.iter().all(|segment| segment == "super") => {
            // `super` at the top of the file names a module of another
            // file, which this rewriting does not see.
            let mut at = module;
            for _ in path {
                at = modules.get(at?)?.parent;
            }
            Scope::Module(at)
        }
        _ => return None,
    };
    let item = constants
        .iter()
        .position(|item| item.name == *name && item.scope == scope)?;
    let prefix: String = path.iter().map(|segment| format!("{segment}::")).collect();
    Some((item, prefix))
}

/// Whether an item at `span` is mutated, by the `cfg` regions around it:
/// `None` when one is false on H, else whether one is not known here.
fn item_cfg(span: Span, regions: &[(Span, Option<bool>)]) -> Option<bool> {
    let mut unknown = false;
    for (region, value) in regions {
        if within(span, *region) {
            match value {
                Some(false) => return None,
                Some(true) => {}
                None => unknown = true,
            }
        }
    }
    Some(unknown)
}

/// The values of the genre `value` for a function whose written return
/// type is `ty` (empty when there is none), in the order of plan 6.10;
/// `self_ty` is the type that `Self` names there, if any.
pub fn values(ty: &str, self_ty: Option<&str>, krate: &Crate) -> Vec<String> {
    let mut parser = TypeReader::new(ty);
    if parser.words.is_empty() {
        return vec![String::new()];
    }
    let read = parser.ty();
    if parser.at < parser.words.len() {
        return Vec::new();
    }
    match read {
        Type::Unit => vec![String::new()],
        read => type_values(&read, self_ty, krate, 0),
    }
}

/// The types that `text` declares with `Default` in their `#[derive(..)]`
/// or with an `impl Default for` them, by name.
pub fn defaults(text: &str) -> Vec<String> {
    let tokens = code(text);
    let word = |at: usize| word(text, &tokens, at);
    let mut found: Vec<(usize, String)> = Vec::new();
    let mut at = 0;
    // mutant-equivalent: (`<` to `<=`) past the last token the word is
    // empty, and the loop ends one step later.
    while at < tokens.len() {
        // mutant-equivalent: (the second `&&` to `||` only) `derive` stands
        // only in attributes; one that `#[` does not begin is inside
        // `cfg_attr(..)`, and the word after its group is no item.
        if word(at) == "#" && word(at + 1) == "[" && word(at + 2) == "derive" {
            // mutant-equivalent: (`+` to `*`, `1` to `0`) `close` from the
            // `#` skips it and finds the same `]`.
            let Some(end) = close(text, &tokens, at + 1) else {
                break;
            };
            // mutant-equivalent: (`3` to `0`, `2`, `4`) the words added or
            // left out are `#`, `[`, `derive` and `(`, none `Default`.
            let derived = (at + 3..end).any(|inner| word(inner) == "Default");
            at = end + 1;
            if !derived {
                continue;
            }
            let mut next = at;
            loop {
                match word(next) {
                    // mutant-equivalent: (`+` to `*`, `1` to `0`) `close`
                    // from the `#` skips it and finds the same `]`.
                    "#" => match close(text, &tokens, next + 1) {
                        Some(end) => next = end + 1,
                        None => break,
                    },
                    "pub" if word(next + 1) == "(" => {
                        // mutant-equivalent: (the first `+` to `*`, its `1`
                        // to `0`) `close` from `pub` skips it and finds the
                        // same `)`.
                        next = close(text, &tokens, next + 1).map_or(tokens.len(), |end| end + 1);
                    }
                    "pub" => next += 1,
                    "struct" | "enum" | "union" => {
                        found.push((next, word(next + 1).to_string()));
                        break;
                    }
                    _ => break,
                }
            }
            continue;
        }
        at += 1;
    }
    for block in impls(text, &tokens) {
        if block.implements.as_deref() == Some("Default")
            && let Some(name) = block.self_ty
        {
            found.push((block.body.start, name));
        }
    }
    found.sort();
    let mut names: Vec<String> = Vec::new();
    for (_, name) in found {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

// ---- reading the file ------------------------------------------------

/// The tokens of `text` that the parser of expressions reads: no trivia
/// and no doc comments.
pub(super) fn code(text: &str) -> Vec<Token> {
    rustlex::tokens(text)
        .into_iter()
        .filter(|token| {
            !token.kind.is_trivia()
                && !matches!(
                    token.kind,
                    TokenKind::OuterLineDoc
                        | TokenKind::InnerLineDoc
                        | TokenKind::OuterBlockDoc
                        | TokenKind::InnerBlockDoc
                )
        })
        .collect()
}

pub(super) fn word<'t>(text: &'t str, tokens: &[Token], at: usize) -> &'t str {
    tokens
        .get(at)
        .and_then(|token| token.span.text(text))
        .unwrap_or("")
}

/// The index of the token that begins at byte `offset`.
fn index(tokens: &[Token], offset: usize) -> Option<usize> {
    tokens
        .binary_search_by_key(&offset, |token| token.span.start)
        .ok()
}

/// The index of the token that closes the group opened at `open`.
pub(super) fn close(text: &str, tokens: &[Token], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for at in open..tokens.len() {
        match word(text, tokens, at) {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(at);
                }
            }
            _ => {}
        }
    }
    None
}

/// Whether `inner` lies in `outer`.
pub(super) fn within(inner: Span, outer: Span) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

/// Whether a function with the words `qualifiers` before its `fn` has
/// a body without mutants: plan 6.10, "`unsafe` blocks and the bodies of
/// `unsafe fn`", "`const fn` bodies".
fn unmutated(qualifiers: &[&str]) -> bool {
    qualifiers
        .iter()
        .any(|word| matches!(*word, "unsafe" | "const"))
}

/// The places of `text` in which no mutant is generated, whatever code
/// they hold (plan 6.10, "Where nothing is mutated"): `unsafe` and
/// `const` blocks, the bodies of `unsafe fn` and `const fn`, and the
/// items whose `cfg` is false on H. Attributes on statements and
/// expressions are not read here. A text that `rustlex` cannot read
/// has no function bodies among them.
pub(super) fn silent(text: &str) -> Vec<Span> {
    let tokens = code(text);
    let mut found: Vec<Span> = item_cfgs(text, &tokens)
        .into_iter()
        .filter(|(_, value)| *value == Some(false))
        .map(|(span, _)| span)
        .collect();
    for at in 0..tokens.len() {
        if !matches!(word(text, &tokens, at), "unsafe" | "const")
            || word(text, &tokens, at + 1) != "{"
        {
            continue;
        }
        if let (Some(first), Some(last)) = (
            tokens.get(at),
            close(text, &tokens, at + 1).and_then(|end| tokens.get(end)),
        ) {
            found.push(Span {
                start: first.span.start,
                end: last.span.end,
            });
        }
    }
    let functions = rustlex::items(text).map_or_else(|_| Vec::new(), |items| items.functions);
    for function in functions {
        let Some(body) = function.body else { continue };
        let Some(open) = index(&tokens, body.start) else {
            continue;
        };
        if signature(text, &tokens, &function.attributes, function.span, open)
            .is_some_and(|signature| unmutated(&signature.qualifiers))
        {
            found.push(body);
        }
    }
    found
}

/// The groups of macro invocations and `macro_rules!` definitions, whose
/// tokens are the macro's, not code (plan 6.10).
fn macros(text: &str, tokens: &[Token]) -> Vec<Span> {
    let mut found = Vec::new();
    for at in 0..tokens.len() {
        let ident = tokens
            .get(at)
            .is_some_and(|token| matches!(token.kind, TokenKind::Ident | TokenKind::RawIdent));
        if !ident || word(text, tokens, at + 1) != "!" {
            continue;
        }
        let open = if word(text, tokens, at) == "macro_rules" {
            at + 3
        } else {
            at + 2
        };
        if !matches!(word(text, tokens, open), "(" | "[" | "{") {
            continue;
        }
        if let (Some(first), Some(last)) = (
            tokens.get(open),
            close(text, tokens, open).and_then(|end| tokens.get(end)),
        ) {
            found.push(Span {
                start: first.span.start,
                end: last.span.end,
            });
        }
    }
    found
}

/// An `impl` block: its braces, the last path segment of its trait, and
/// that of its type.
struct Impl {
    body: Span,
    implements: Option<String>,
    self_ty: Option<String>,
}

fn impls(text: &str, tokens: &[Token]) -> Vec<Impl> {
    let word = |at: usize| word(text, tokens, at);
    let mut found = Vec::new();
    for at in 0..tokens.len() {
        // An item begins the text or follows an item, an attribute or a
        // qualifier; `impl Trait` in a type follows something else.
        let item = at.checked_sub(1).is_none_or(|before| {
            matches!(word(before), "}" | ";" | "]" | "{" | "unsafe" | "default")
        });
        if word(at) != "impl" || !item {
            continue;
        }
        let (mut angle, mut last, mut implements, mut ended) = (0i32, None, None, false);
        // mutant-equivalent: (`+` to `*`, `1` to `0`) the loop reads `impl`
        // first, a keyword, which no arm takes.
        let mut next = at + 1;
        let open = loop {
            let Some(token) = tokens.get(next) else {
                break None;
            };
            match word(next) {
                "<" => angle += 1,
                "<<" => angle += 2,
                ">" => angle -= 1,
                ">>" => angle -= 2,
                "(" | "[" => match close(text, tokens, next) {
                    Some(end) => next = end,
                    None => break None,
                },
                // mutant-equivalent: not equivalent, but out of reach of the
                // cap: `tests::an_impl_names_its_type_outside_generics_and_where`
                // fails on the guard `true` (checked by hand, 2026-12-15), and
                // the cheaper covering tests fill the 0.2 s of CPU a mutant
                // may spend (user's decision of 2026-12-11).
                "for" if angle == 0 => implements = last.take(),
                // mutant-equivalent: (guard `true`) the grammar of an impl
                // header admits a `where` only after its generics and types,
                // never inside angle brackets.
                "where" if angle == 0 => ended = true,
                "{" | ";" if angle == 0 => break Some(next),
                name if angle == 0
                    && !ended
                    && matches!(token.kind, TokenKind::Ident | TokenKind::RawIdent)
                    && !expr::keyword(name) =>
                {
                    last = Some(name.to_string());
                }
                _ => {}
            }
            next += 1;
        };
        let Some(open) = open else { continue };
        if let (Some(first), Some(end)) = (
            tokens.get(open),
            close(text, tokens, open).and_then(|end| tokens.get(end)),
        ) {
            found.push(Impl {
                body: Span {
                    start: first.span.start,
                    end: end.span.end,
                },
                implements,
                self_ty: last,
            });
        }
    }
    found
}

/// What the signature of a function says.
struct Signature<'t> {
    /// The words before `fn`.
    qualifiers: Vec<&'t str>,
    /// The byte where the name begins.
    name: usize,
    /// The written return type.
    returns: Option<Span>,
}

fn signature<'t>(
    text: &'t str,
    tokens: &[Token],
    attributes: &[Span],
    span: Span,
    open: usize,
) -> Option<Signature<'t>> {
    let mut at = tokens.partition_point(|token| token.span.start < span.start);
    let mut qualifiers = Vec::new();
    // mutant-equivalent: (`<` to `<=`) the `fn` of a function comes before
    // the `{` of its body, and the loop ends there.
    while at < open {
        let token = tokens.get(at)?;
        if !attributes
            .iter()
            .any(|attribute| within(token.span, *attribute))
        {
            let word = word(text, tokens, at);
            if word == "fn" {
                break;
            }
            qualifiers.push(word);
        }
        at += 1;
    }
    let name = tokens.get(at + 1)?.span.start;
    let mut next = at + 2;
    if word(text, tokens, next) == "<" {
        let mut angle = 0i32;
        loop {
            match word(text, tokens, next) {
                "<" => angle += 1,
                ">" => angle -= 1,
                ">>" => angle -= 2,
                // mutant-equivalent: (arm) `rustlex::items` takes a body
                // only at a `{` after the angles from `fn` close, counted
                // at least as high as here, so the count falls to 0 before
                // the end of the text.
                "" => return None,
                _ => {}
            }
            next += 1;
            // mutant-equivalent: (`<=` to `==` only) a `>>` lowers the count
            // by 2 only where two groups close, so it never falls below 0.
            if angle <= 0 {
                break;
            }
        }
    }
    next = close(text, tokens, next)? + 1;
    let mut returns = None;
    if word(text, tokens, next) == "->" {
        let first = next + 1;
        let mut last = first;
        while last < open && word(text, tokens, last) != "where" {
            last += 1;
        }
        if let (Some(first), Some(last)) = (
            tokens.get(first),
            last.checked_sub(1).and_then(|last| tokens.get(last)),
        ) {
            returns = Some(Span {
                start: first.span.start,
                end: last.span.end,
            });
        }
    }
    Some(Signature {
        qualifiers,
        name,
        returns,
    })
}

/// The byte after the `{` that opens at `open` and the inner attributes
/// that follow it.
fn inner_attributes_end(text: &str, tokens: &[Token], open: usize) -> usize {
    let mut at = open + 1;
    while word(text, tokens, at) == "#" && word(text, tokens, at + 1) == "!" {
        // mutant-equivalent: (`2` to `0`, `2` to `1`) `close` passes the
        // `#` and the `!`, which open no group, to the `[` after them.
        match close(text, tokens, at + 2) {
            Some(end) => at = end + 1,
            None => break,
        }
    }
    tokens
        .get(at - 1)
        .map_or(text.len(), |token| token.span.end)
}

// ---- cfg -------------------------------------------------------------

/// The items that follow a `#[cfg(..)]` attribute, with its value on H:
/// `Some` when known, `None` when not (plan 6.10). Attributes on
/// statements and expressions are found by the parser of expressions.
fn item_cfgs(text: &str, tokens: &[Token]) -> Vec<(Span, Option<bool>)> {
    let word = |at: usize| word(text, tokens, at);
    let mut found = Vec::new();
    for at in 0..tokens.len() {
        // mutant-equivalent: (`||` to `&&`) `cfg` below returns `None` for
        // any group that does not begin with `#[`, and the token is passed.
        if word(at) != "#" || word(at + 1) != "[" {
            continue;
        }
        // mutant-equivalent: (`+` to `*`, `1` to `0`) `close` from the `#`
        // skips it and finds the same `]`, for `#` opens no group.
        let Some(end) = close(text, tokens, at + 1) else {
            continue;
        };
        let (Some(first), Some(last)) = (tokens.get(at), tokens.get(end)) else {
            continue;
        };
        let Some(value) = cfg(
            text,
            Span {
                start: first.span.start,
                end: last.span.end,
            },
        ) else {
            continue;
        };
        let mut next = end + 1;
        // mutant-equivalent: (`&&` to `||` only) in Rust that compiles, no
        // token but `#` is followed by `[` where an item may begin.
        while word(next) == "#" && word(next + 1) == "[" {
            // mutant-equivalent: (`+` to `*`, `1` to `0`) `close` from the
            // `#`, which opens no group, finds the same `[`.
            match close(text, tokens, next + 1) {
                Some(end) => next = end + 1,
                None => break,
            }
        }
        if !matches!(
            word(next),
            "pub"
                | "fn"
                | "mod"
                | "impl"
                | "struct"
                | "enum"
                | "trait"
                | "const"
                | "static"
                | "use"
                | "type"
                | "unsafe"
                | "async"
                | "extern"
                | "union"
                | "macro_rules"
                | "default"
        ) {
            continue;
        }
        let mut depth = 0usize;
        let mut stop = None;
        // mutant-equivalent: (`<` to `<=`) past the last token the word is
        // empty, which matches no arm, and the loop ends one step later.
        while next < tokens.len() {
            match word(next) {
                "{" if depth == 0 => {
                    stop = close(text, tokens, next);
                    break;
                }
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => match depth.checked_sub(1) {
                    Some(less) => depth = less,
                    None => break,
                },
                ";" if depth == 0 => {
                    stop = Some(next);
                    break;
                }
                _ => {}
            }
            next += 1;
        }
        if let Some(last) = stop.and_then(|stop| tokens.get(stop)) {
            found.push((
                Span {
                    start: first.span.start,
                    end: last.span.end,
                },
                value,
            ));
        }
    }
    found
}

/// The value on H of the attribute `#[cfg(..)]` at `attribute`: `None`
/// when it is another attribute, `Some(None)` when the value is not known
/// here.
fn cfg(text: &str, attribute: Span) -> Option<Option<bool>> {
    let inner = attribute.text(text)?;
    let words: Vec<&str> = code(inner)
        .iter()
        .filter_map(|token| token.span.text(inner))
        .collect();
    if words.get(..4)? != ["#", "[", "cfg", "("] {
        return None;
    }
    let mut at = 4;
    Some(predicate(&words, &mut at, false))
}

/// One predicate of `cfg` from `words[*at]` on (Rust Reference,
/// `[cfg.syntax]`), three-valued: H is `macos` on `aarch64`, a `unix`;
/// `test` is the value given.
pub(super) fn predicate(words: &[&str], at: &mut usize, test: bool) -> Option<bool> {
    let name = words.get(*at).copied().unwrap_or("");
    *at += 1;
    match words.get(*at).copied() {
        Some("(") => {
            *at += 1;
            let mut values = Vec::new();
            while !matches!(words.get(*at).copied(), Some(")") | None) {
                values.push(predicate(words, at, test));
                if words.get(*at).copied() == Some(",") {
                    *at += 1;
                }
            }
            *at += 1;
            match name {
                "all" if values.contains(&Some(false)) => Some(false),
                "all" if values.iter().all(|value| *value == Some(true)) => Some(true),
                "any" if values.contains(&Some(true)) => Some(true),
                "any" if values.iter().all(|value| *value == Some(false)) => Some(false),
                "not" => values.first().copied().flatten().map(|value| !value),
                _ => None,
            }
        }
        Some("=") => {
            let value = words.get(*at + 1).copied().unwrap_or("").trim_matches('"');
            *at += 2;
            match name {
                "target_os" => Some(value == "macos"),
                "target_arch" => Some(value == "aarch64"),
                "target_family" => Some(value == "unix"),
                _ => None,
            }
        }
        _ => match name {
            "unix" => Some(true),
            "test" => Some(test),
            "windows" => Some(false),
            _ => None,
        },
    }
}

// ---- values ----------------------------------------------------------

/// A written type, as far as the values of `value` care.
#[derive(Clone)]
enum Type {
    Unit,
    Never,
    Tuple(Vec<Type>),
    Ref {
        mutable: bool,
        inner: Box<Type>,
    },
    Slice,
    /// `[T; N]`, with the words of `N` joined by spaces.
    Array(Box<Type>, String),
    Path {
        name: String,
        /// Whether the path is one word, so without arguments.
        single: bool,
        args: Vec<Type>,
    },
    Other,
}

struct TypeReader {
    words: Vec<String>,
    at: usize,
}

impl TypeReader {
    fn new(text: &str) -> TypeReader {
        let mut words = Vec::new();
        for token in code(text) {
            match token.span.text(text).unwrap_or("") {
                ">>" => words.extend([">".to_string(), ">".to_string()]),
                "&&" => words.extend(["&".to_string(), "&".to_string()]),
                word => words.push(word.to_string()),
            }
        }
        TypeReader { words, at: 0 }
    }

    fn word(&self) -> &str {
        self.words.get(self.at).map_or("", String::as_str)
    }

    fn eat(&mut self, word: &str) -> bool {
        let found = self.word() == word;
        if found {
            self.at += 1;
        }
        found
    }

    /// Skips to the end of the type that began before: a `,`, `>`, `)`,
    /// `]` or `;` outside every group, or the end.
    fn rest(&mut self) -> Type {
        let mut depth = 0usize;
        loop {
            match self.word() {
                "" => return Type::Other,
                "<" | "(" | "[" => depth += 1,
                ">" | ")" | "]" | "," | ";" if depth == 0 => return Type::Other,
                ">" | ")" | "]" => depth -= 1,
                _ => {}
            }
            self.at += 1;
        }
    }

    fn ty(&mut self) -> Type {
        match self.word() {
            "(" => {
                self.at += 1;
                let mut elements = Vec::new();
                let mut comma = false;
                while !matches!(self.word(), ")" | "") {
                    elements.push(self.ty());
                    comma = self.eat(",");
                    if !comma {
                        break;
                    }
                }
                if !self.eat(")") {
                    return self.rest();
                }
                match elements.len() {
                    0 => Type::Unit,
                    1 if !comma => elements.pop().unwrap_or(Type::Other),
                    _ => Type::Tuple(elements),
                }
            }
            // mutant-equivalent: (deleted) `path` reads `!` with `rest`,
            // which takes the one word and gives `Other`, of no value like
            // `Never`.
            "!" => {
                self.at += 1;
                Type::Never
            }
            "&" => {
                self.at += 1;
                if self.word().starts_with('\'') {
                    self.at += 1;
                }
                let mutable = self.eat("mut");
                let inner = self.ty();
                Type::Ref {
                    mutable,
                    inner: Box::new(inner),
                }
            }
            "[" => {
                self.at += 1;
                let inner = self.ty();
                if self.eat("]") {
                    return Type::Slice;
                }
                if !self.eat(";") {
                    return self.rest();
                }
                let mut length = Vec::new();
                let mut depth = 0usize;
                loop {
                    match self.word() {
                        "" => return Type::Other,
                        "]" if depth == 0 => break,
                        "(" | "[" | "{" | "<" => depth += 1,
                        ")" | "]" | "}" | ">" => depth = depth.saturating_sub(1),
                        _ => {}
                    }
                    length.push(self.word().to_string());
                    self.at += 1;
                }
                self.at += 1;
                Type::Array(Box::new(inner), length.join(" "))
            }
            "impl" => {
                // mutant-equivalent: (`1` to `2`) the word skipped is the
                // first of a bound, whose rest `ty` reads through `rest` to
                // the same end; the type is `Other` either way.
                self.at += 1;
                self.ty();
                while self.eat("+") {
                    self.ty();
                }
                Type::Other
            }
            // mutant-equivalent: (deleted, guard `false`) `path` reads the
            // lifetime with `rest`, which stops at the same `+`, `,` or
            // closing word; the type is `Other` either way.
            word if word.starts_with('\'') => {
                // A lifetime as a bound.
                self.at += 1;
                Type::Other
            }
            _ => self.path(),
        }
    }

    fn path(&mut self) -> Type {
        let start = self.at;
        self.eat("::");
        let mut name;
        let mut args = Vec::new();
        loop {
            let word = self.word();
            if word.is_empty()
                || !word
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_alphabetic() || c == '_')
            {
                return self.rest();
            }
            name = word.to_string();
            self.at += 1;
            if self.eat("<") {
                args.clear();
                while !matches!(self.word(), ">" | "") {
                    if self.word().starts_with('\'') {
                        self.at += 1;
                    } else if self.words.get(self.at + 1).is_some_and(|next| next == "=") {
                        // `Item = T`.
                        self.at += 2;
                        args.push(self.ty());
                    } else {
                        args.push(self.ty());
                    }
                    if !self.eat(",") {
                        break;
                    }
                }
                if !self.eat(">") {
                    return self.rest();
                }
            }
            if !self.eat("::") {
                break;
            }
        }
        let single = self.at - start == 1;
        Type::Path { name, single, args }
    }
}

/// How many aliases deep a type is followed; an alias that names itself
/// through others ends here with no values.
const ALIAS_DEPTH: usize = 8;

/// Whether every value of `ty` is `Copy`, so that `[V; N]` is written.
/// Whether `text` begins with a block or control flow expression (Rust
/// Reference, `[stmt.expr]`): `{`, a label or `unsafe`, `if`, `match`,
/// `loop`, `while`, `for`, `const`, `async` before a block. A character
/// literal also begins with `'`; it is taken in, which costs nothing.
fn block_first(text: &str) -> bool {
    let text = text.trim_start();
    let word: String = text
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    text.starts_with(['{', '\''])
        || matches!(
            word.as_str(),
            "unsafe" | "if" | "match" | "loop" | "while" | "for" | "const" | "async"
        )
}

fn copy(ty: &Type) -> bool {
    match ty {
        Type::Unit => true,
        Type::Tuple(elements) => elements.iter().all(copy),
        Type::Ref { mutable, .. } => !mutable,
        Type::Array(inner, _) => copy(inner),
        Type::Path { name, args, .. } => match name.as_str() {
            "bool" | "u8" | "u16" | "u32" | "u64" | "u128" | "usize" | "i8" | "i16" | "i32"
            | "i64" | "i128" | "isize" | "f32" | "f64" => true,
            "Option" => args.first().is_some_and(copy),
            _ => false,
        },
        Type::Never | Type::Slice | Type::Other => false,
    }
}

/// `ty` with each single-segment name of `params` replaced by the
/// argument at its place; an array whose length names a parameter becomes
/// [`Type::Other`], as the length the argument gives is not kept.
fn substitute(ty: &Type, params: &[String], args: &[Type]) -> Type {
    let each = |types: &[Type]| -> Vec<Type> {
        types
            .iter()
            .map(|ty| substitute(ty, params, args))
            .collect()
    };
    match ty {
        Type::Path {
            name, single: true, ..
        } => params
            .iter()
            .position(|param| param == name)
            .and_then(|at| args.get(at))
            .map_or_else(|| ty.clone(), Type::clone),
        Type::Path {
            name,
            single,
            args: own,
        } => Type::Path {
            name: name.clone(),
            single: *single,
            args: each(own),
        },
        Type::Tuple(elements) => Type::Tuple(each(elements)),
        Type::Ref { mutable, inner } => Type::Ref {
            mutable: *mutable,
            inner: Box::new(substitute(inner, params, args)),
        },
        Type::Array(_, length)
            if length
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .any(|word| params.iter().any(|param| param == word)) =>
        {
            Type::Other
        }
        Type::Array(inner, length) => {
            Type::Array(Box::new(substitute(inner, params, args)), length.clone())
        }
        Type::Unit | Type::Never | Type::Slice | Type::Other => ty.clone(),
    }
}

/// The type that the alias `name` of the crate names for `args`, when the
/// crate declares it once (or each time alike) and its text is read.
fn alias(name: &str, args: &[Type], krate: &Crate) -> Option<Type> {
    let mut found = krate.aliases.iter().filter(|alias| alias.name == name);
    let first = found.next()?;
    if found.any(|other| other != first) {
        return None;
    }
    let mut reader = TypeReader::new(&first.body);
    let body = reader.ty();
    (reader.at == reader.words.len()).then(|| substitute(&body, &first.params, args))
}

/// The values of `ty`; `depth` counts the aliases followed to reach it.
fn type_values(ty: &Type, self_ty: Option<&str>, krate: &Crate, depth: usize) -> Vec<String> {
    let inner = |ty: &Type| type_values(ty, self_ty, krate, depth);
    let first = |ty: &Type| inner(ty).into_iter().next();
    let each = |ty: Option<&Type>, wrap: &dyn Fn(String) -> String| -> Vec<String> {
        ty.map(|ty| inner(ty).into_iter().map(wrap).collect())
            .unwrap_or_default()
    };
    let default = || vec!["Default::default()".to_string()];
    // How a value names a type of `alloc` in `module`: by the prelude in
    // a crate with `std`, by its path in a `no_std` crate with `alloc`,
    // not at all in one without.
    let alloc = |module: &str| match (krate.no_std, krate.alloc) {
        (false, _) => Some(String::new()),
        (true, true) => Some(format!("alloc::{module}")),
        (true, false) => None,
    };
    match ty {
        Type::Unit => vec!["()".to_string()],
        Type::Never | Type::Slice | Type::Other => Vec::new(),
        Type::Array(inner, length) => each(copy(inner).then_some(&**inner), &|value| {
            format!("[{value}; {length}]")
        }),
        Type::Tuple(elements) => elements
            .iter()
            .map(first)
            .collect::<Option<Vec<_>>>()
            .map(|firsts| match firsts.as_slice() {
                [one] => vec![format!("({one},)")],
                _ => vec![format!("({})", firsts.join(", "))],
            })
            .unwrap_or_default(),
        Type::Ref { mutable, inner } => match (&**inner, mutable) {
            (
                Type::Path {
                    name, single: true, ..
                },
                false,
            ) if name == "str" => {
                vec!["\"\"".to_string(), "\"xyzzy\"".to_string()]
            }
            (Type::Slice, false) => vec!["&[]".to_string()],
            (Type::Slice, true) => vec!["&mut []".to_string()],
            _ => Vec::new(),
        },
        Type::Path { name, single, args } => {
            let arg = args.first();
            match name.as_str() {
                "bool" => vec!["true".to_string(), "false".to_string()],
                "u8" | "u16" | "u32" | "u64" | "u128" | "usize" => {
                    vec!["0".to_string(), "1".to_string()]
                }
                "i8" | "i16" | "i32" | "i64" | "i128" | "isize" => {
                    vec!["0".to_string(), "1".to_string(), "-1".to_string()]
                }
                "f32" | "f64" => vec!["0.0".to_string(), "1.0".to_string()],
                "String" => alloc("string::").map_or_else(Vec::new, |path| {
                    vec![
                        format!("{path}String::new()"),
                        "\"xyzzy\".into()".to_string(),
                    ]
                }),
                "Vec" => alloc("vec::").map_or_else(Vec::new, |path| {
                    let mut found = vec![format!("{path}Vec::new()")];
                    if let Some(value) = arg.and_then(first) {
                        let crate_path = if krate.no_std { "alloc::" } else { "" };
                        found.push(format!("{crate_path}vec![{value}]"));
                    }
                    found
                }),
                "Box" | "Rc" | "Arc" => {
                    let module = match name.as_str() {
                        "Box" => "boxed::",
                        "Rc" => "rc::",
                        _ => "sync::",
                    };
                    alloc(module).map_or_else(Vec::new, |path| {
                        each(arg, &|value| format!("{path}{name}::new({value})"))
                    })
                }
                "Option" => {
                    let mut found = vec!["None".to_string()];
                    found.extend(each(arg, &|value| format!("Some({value})")));
                    found
                }
                "Result" => each(arg, &|value| format!("Ok({value})")),
                "HashMap" | "BTreeMap" | "HashSet" | "BTreeSet" | "VecDeque" | "PathBuf" => {
                    default()
                }
                // mutant-equivalent: (guard `true`) `Self` is a keyword
                // that may only begin a path, so a path of several names
                // that ends in it does not compile (E0433).
                "Self" if *single => {
                    if self_ty.is_some_and(|self_ty| krate.defaults.contains(self_ty)) {
                        default()
                    } else {
                        Vec::new()
                    }
                }
                "ExitCode" if !krate.no_std => vec![
                    "std::process::ExitCode::SUCCESS".to_string(),
                    "std::process::ExitCode::FAILURE".to_string(),
                ],
                name if krate.defaults.contains(name) => default(),
                name if depth < ALIAS_DEPTH => alias(name, args, krate)
                    .map(|ty| type_values(&ty, self_ty, krate, depth + 1))
                    .unwrap_or_default(),
                _ => Vec::new(),
            }
        }
    }
}

// ---- the places ------------------------------------------------------

/// One place of the copy that is written differently.
#[derive(Debug, Clone)]
struct Node {
    /// The original text it replaces; empty for an insertion.
    span: Span,
    /// The byte by which it is named.
    at: usize,
    edit: Edit,
    function: String,
    cfg: bool,
}

#[derive(Debug, Clone)]
enum Edit {
    Binary {
        op: String,
        lhs: Span,
        rhs: Span,
        with: &'static [&'static str],
    },
    Assign {
        op: String,
        lhs: Span,
        rhs: Span,
        with: &'static [&'static str],
    },
    Unary {
        op: String,
        operand: Span,
    },
    Literal {
        original: String,
        with: Vec<String>,
    },
    Delete,
    Guard,
    Arm {
        guarded: bool,
    },
    Value {
        ty: Option<String>,
        with: Vec<String>,
    },
    Use,
    /// The siblings of a `const` or `static` item, after its `;`.
    /// `mixed`: the item also has uses that keep the original value.
    Constant {
        item: usize,
        mixed: bool,
    },
    /// A use of an item with siblings, by the path `prefix` and its name.
    Read {
        item: usize,
        borrowed: bool,
        indexed: bool,
        prefix: String,
    },
    /// A read that the file alone cannot resolve, by index into
    /// [`Analysis::outward`]; written as [`Links`] says.
    Outward {
        index: usize,
        borrowed: bool,
        indexed: bool,
    },
    /// A read of an item of another file.
    Remote {
        target: Target,
        borrowed: bool,
        indexed: bool,
    },
}

impl Edit {
    /// Which of two edits of the same text is outside the other.
    ///
    /// Only edits of equal spans compare by rank, and few kinds ever share
    /// one: a match guard and its arm (the arm's span is the guard's), each
    /// of them and the operator that is the whole guard, and a `-` and the
    /// literal it negates. `Use` (the start of an inline module), `Value`
    /// (the start of a function body) and `Constant` (the end of a `const`
    /// item) are empty spans that never fall on one place; a deletion ends
    /// at its statement's `;` or `}`, an assignment is never a guard, and a
    /// read is never a whole guard, as a `bool` constant gets no mutant.
    /// The sort is stable and the walk pushes a guard before its arm, so
    /// equal ranks keep the guard outside.
    fn rank(&self) -> u8 {
        match self {
            // mutant-equivalent: (`0` to `1`) no other edit shares the
            // empty span of a `Use` or a `Constant`: see above.
            Edit::Use | Edit::Constant { .. } => 0,
            // mutant-equivalent: (`1` to `0`, `1` to `2`) no other edit
            // shares the empty span of a `Value`: see above.
            Edit::Value { .. } => 1,
            // mutant-equivalent: (`6` to `0`, `6` to `5`, `6` to `7`) a
            // read shares its span with no edit of another kind: see above.
            Edit::Read { .. } | Edit::Outward { .. } | Edit::Remote { .. } => 6,
            // mutant-equivalent: (`2` to `0`, `2` to `1`, `2` to `3`) a
            // deletion shares its span with no other edit: see above.
            Edit::Delete => 2,
            // mutant-equivalent: (`3` to `0`, `3` to `2`, `3` to `4`) the
            // guard stays outside its arm, pushed first, and its operator.
            Edit::Guard => 3,
            // mutant-equivalent: (`4` to `3`) the arm stays inside its
            // guard, pushed first: see above.
            Edit::Arm { .. } => 4,
            Edit::Unary { .. } => 5,
            // mutant-equivalent: (`6` to `7`) the literal stays inside the
            // `-` that shares its span, the only edit that does.
            Edit::Literal { .. } => 6,
            // mutant-equivalent: (`7` to `6`, `7` to `8`) the operator stays
            // inside the guard and the arm, the only edits sharing its span.
            Edit::Binary { .. } => 7,
            // mutant-equivalent: (`8` to `0`, `8` to `7`, `8` to `9`) an
            // assignment shares its span with no other edit: see above.
            Edit::Assign { .. } => 8,
        }
    }

    fn genre(&self) -> Genre {
        match self {
            Edit::Binary { .. } => Genre::Binary,
            Edit::Assign { .. } => Genre::Assign,
            Edit::Unary { .. } => Genre::Unary,
            Edit::Literal { .. } => Genre::Literal,
            Edit::Delete => Genre::Delete,
            Edit::Guard => Genre::Guard,
            Edit::Arm { .. } => Genre::Arm,
            Edit::Value { .. } | Edit::Use => Genre::Value,
            Edit::Constant { .. }
            | Edit::Read { .. }
            | Edit::Outward { .. }
            | Edit::Remote { .. } => Genre::Constant,
        }
    }
}

/// The replacements of a binary operator (plan 6.10, "Replacements of
/// `binary` and `assign`").
fn replacements(op: &str) -> &'static [&'static str] {
    match op {
        "==" => &["!="],
        "!=" => &["=="],
        "<" => &["<=", ">", "=="],
        "<=" => &["<", ">=", "==", ">"],
        ">" => &[">=", "<", "=="],
        ">=" => &[">", "<=", "==", "<"],
        "&&" => &["||"],
        "||" => &["&&"],
        "+" => &["-", "*"],
        "-" => &["+", "/"],
        "*" => &["+", "/"],
        "/" => &["*", "%"],
        "%" => &["/", "+"],
        "&" => &["|", "^"],
        "|" => &["&", "^"],
        "^" => &["&", "|"],
        "<<" => &[">>"],
        ">>" => &["<<"],
        _ => &[],
    }
}

/// The largest value of an unsigned or signed integer type, and the
/// magnitude of the smallest of a signed one; H's `usize` has 64 bits.
pub(super) fn bounds(suffix: &str) -> (Option<u128>, Option<u128>) {
    let bits = match suffix {
        "u8" | "i8" => 8,
        "u16" | "i16" => 16,
        "u32" | "i32" => 32,
        "u64" | "i64" | "usize" | "isize" => 64,
        "u128" | "i128" => 128,
        _ => return (None, None),
    };
    let signed = suffix.starts_with('i');
    let max = if signed {
        (1u128 << (bits - 1)) - 1
    } else {
        u128::MAX >> (128 - bits)
    };
    (Some(max), signed.then(|| max + 1))
}

/// The variants of an integer literal (plan 6.10, "Rules of `literal`"),
/// written with `suffix`, inside the range of the type `bound`.
pub(super) fn literal_values(
    value: u128,
    negative: bool,
    suffix: &str,
    bound: &str,
) -> Vec<String> {
    let (max, min) = bounds(bound);
    let written = |magnitude: u128, minus: bool| {
        if minus && magnitude != 0 {
            format!("-{magnitude}{suffix}")
        } else {
            format!("{magnitude}{suffix}")
        }
    };
    let candidates: Vec<Option<String>> = if negative {
        vec![
            value.checked_sub(1).map(|less| written(less, true)),
            value
                .checked_add(1)
                .filter(|more| min.is_none_or(|min| *more <= min) && !bound.starts_with('u'))
                .map(|more| written(more, true)),
            Some(written(0, false)),
        ]
    } else {
        vec![
            value
                .checked_add(1)
                .filter(|more| max.is_none_or(|max| *more <= max))
                .map(|more| written(more, false)),
            value.checked_sub(1).map(|less| written(less, false)),
            Some(written(0, false)),
        ]
    };
    let original = written(value, negative);
    let mut found: Vec<String> = Vec::new();
    for candidate in candidates.into_iter().flatten() {
        if candidate != original && !found.contains(&candidate) {
            found.push(candidate);
        }
    }
    found
}

impl Node {
    fn of(text: &str, site: Site, function: &str) -> Option<Node> {
        let word = |span: Span| span.text(text).unwrap_or_default().to_string();
        let edit = match site.kind {
            Kind::Binary { op, lhs, rhs } => {
                let with = replacements(&word(op));
                Edit::Binary {
                    op: word(op),
                    lhs,
                    rhs,
                    with,
                }
            }
            Kind::Assign { op, lhs, rhs } => {
                let op = word(op);
                let with = replacements(op.strip_suffix('=').unwrap_or_default());
                Edit::Assign { op, lhs, rhs, with }
            }
            Kind::Unary { op, operand } => Edit::Unary {
                op: word(op),
                operand,
            },
            Kind::Literal {
                value,
                negative,
                suffix,
            } => Edit::Literal {
                original: word(site.span),
                with: literal_values(value, negative, &suffix, &suffix),
            },
            Kind::Delete => Edit::Delete,
            Kind::Guard => Edit::Guard,
            Kind::Arm => Edit::Arm {
                guarded: site.span.start != site.span.end,
            },
            Kind::Path { .. } => return None,
        };
        let empty = match &edit {
            // mutant-equivalent: (arm) every operator that `expr` pushes as
            // a site has replacements.
            Edit::Binary { with, .. } | Edit::Assign { with, .. } => with.is_empty(),
            // mutant-equivalent: (arm) only `-0u8` and the like get no
            // value, and no crate that builds negates an unsigned literal
            // (E0600).
            Edit::Literal { with, .. } => with.is_empty(),
            _ => false,
        };
        (!empty).then(|| Node {
            span: site.span,
            at: site.at,
            edit,
            function: function.to_string(),
            cfg: false,
        })
    }
}

/// The children of each node, by index, and last the roots.
fn tree(nodes: &[Node]) -> Vec<Vec<usize>> {
    let mut children = vec![Vec::new(); nodes.len() + 1];
    let mut stack: Vec<usize> = Vec::new();
    for (at, node) in nodes.iter().enumerate() {
        while let Some(&top) = stack.last() {
            let encloses = nodes.get(top).is_some_and(|parent| {
                parent.span.start != parent.span.end && within(node.span, parent.span)
            });
            if encloses {
                break;
            }
            stack.pop();
        }
        let parent = stack.last().copied().unwrap_or(nodes.len());
        if let Some(list) = children.get_mut(parent) {
            list.push(at);
        }
        stack.push(at);
    }
    children
}

/// The first token of the visibility (`pub`, `pub(…)`) before the token
/// `keyword`, if it has one.
fn visibility(text: &str, tokens: &[Token], keyword: usize) -> Option<usize> {
    let before = keyword.checked_sub(1)?;
    if word(text, tokens, before) == "pub" {
        return Some(before);
    }
    if tokens.get(before)?.span.text(text)? != ")" {
        return None;
    }
    let mut depth = 0usize;
    let mut at = before;
    loop {
        match tokens.get(at)?.span.text(text)? {
            ")" => depth += 1,
            "(" => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            break;
        }
        at = at.checked_sub(1)?;
    }
    let first = at.checked_sub(1)?;
    (word(text, tokens, first) == "pub").then_some(first)
}

/// The allowances of a sibling of a `constant` item.
const SIBLING: &str = "#[allow(dead_code, non_upper_case_globals)]";

struct Writer<'a> {
    text: &'a str,
    tokens: &'a [Token],
    source: &'a Source<'a>,
    nodes: &'a [Node],
    children: &'a [Vec<usize>],
    constants: &'a [Item],
    /// The local numbers of the mutants written back.
    removed: &'a BTreeSet<u32>,
    /// Per item, the numbers of its mutants, from the pass before.
    ids: Vec<Vec<u32>>,
    /// Per item, the numbers given to its mutants in this pass.
    assigned: Vec<Vec<u32>>,
    out: String,
    mutants: Vec<Mutant>,
    next: u32,
}

impl Writer<'_> {
    /// Writes the whole copy.
    fn all(&mut self) {
        let roots = self.children.last().cloned().unwrap_or_default();
        self.region(
            Span {
                start: 0,
                end: self.text.len(),
            },
            &roots,
        );
    }

    fn original(&mut self, span: Span) {
        self.out.push_str(span.text(self.text).unwrap_or_default());
    }

    /// Writes the original text of `span` with the nodes `inside` in it.
    fn region(&mut self, span: Span, inside: &[usize]) {
        let mut at = span.start;
        for &child in inside {
            let Some(node) = self.nodes.get(child) else {
                continue;
            };
            self.original(Span {
                start: at,
                end: node.span.start,
            });
            self.node(child);
            at = node.span.end;
        }
        self.original(Span {
            start: at,
            end: span.end,
        });
    }

    /// The mutated text of node `index`'s span: ⟨x⟩ of plan 6.10.
    fn mutated(&mut self, index: usize) {
        let inside = self.children.get(index).cloned().unwrap_or_default();
        if let Some(node) = self.nodes.get(index) {
            self.region(node.span, &inside);
        }
    }

    /// Writes the node `index` as the last branch, `{ <expression> }`, in
    /// parentheses when it begins with a block or control flow expression,
    /// which would otherwise end a statement there (Rust Reference,
    /// `[stmt.expr]`). Parentheses around any other expression change
    /// nothing, so the test may take in more than it must.
    fn last_branch(&mut self, index: usize) {
        let text = self
            .nodes
            .get(index)
            .and_then(|node| node.span.text(self.text))
            .unwrap_or_default();
        let wrap = block_first(text);
        self.out.push_str(if wrap { "{ (" } else { "{ " });
        self.mutated(index);
        self.out.push_str(if wrap { ") }" } else { " }" });
    }

    /// Whether the next mutant is written back; if so, its number is
    /// passed over.
    fn removed(&mut self) -> bool {
        let removed = self.removed.contains(&self.next);
        if removed {
            self.next += 1;
        }
        removed
    }

    /// Writes `__m(<id>)` and records the mutant; returns its index in
    /// `mutants` for [`Writer::own`].
    fn switch(&mut self, node: &Node, what: String) -> usize {
        self.out.push_str(&format!("__m({})", self.next));
        self.record(node.edit.genre(), node.at, what, node.cfg, false)
    }

    /// Records the next mutant, named by the byte `at`; returns its index
    /// in `mutants`.
    fn record(&mut self, genre: Genre, at: usize, what: String, cfg: bool, mixed: bool) -> usize {
        let local = self.next;
        self.next += 1;
        self.mutants.push(Mutant {
            local,
            genre,
            line: self.source.line(at),
            column: self.source.column(at),
            what,
            cfg,
            mixed,
            text: None,
            // mutant-equivalent: (`0` to `1`) a site that ends at 0 is a
            // placeholder, set by the caller whatever its start.
            site: Span { start: 0, end: 0 },
        });
        self.mutants.len() - 1
    }

    /// Writes the siblings of `item` (plan 6.10, "Constants").
    fn siblings(&mut self, item: usize, mixed: bool, cfg: bool) {
        let constants = self.constants;
        let Some(found) = constants.get(item) else {
            return;
        };
        for variant in &found.variants {
            if self.removed() {
                continue;
            }
            let start = self.out.len() + 1;
            let mutant = self.record(
                Genre::Constant,
                variant.at,
                variant.what.clone(),
                cfg,
                mixed,
            );
            let local = self.next - 1;
            if let Some(list) = self.assigned.get_mut(item) {
                list.push(local);
            }
            self.out.push(' ');
            self.out.push_str(SIBLING);
            for &(first, last) in &found.cfgs {
                self.out.push(' ');
                self.out
                    .push_str(&constant::flat(self.text, self.tokens, first, last, &[]));
            }
            self.out.push(' ');
            // With the visibility of the item, so that a read in another
            // file reaches them.
            if let Some(first) = visibility(self.text, self.tokens, found.keyword) {
                self.out.push_str(&constant::flat(
                    self.text,
                    self.tokens,
                    first,
                    found.keyword - 1,
                    &[],
                ));
                self.out.push(' ');
            }
            self.out
                .push_str(word(self.text, self.tokens, found.keyword));
            self.out.push_str(&format!(" __m{local}_{}", found.name));
            self.out.push_str(&constant::flat(
                self.text,
                self.tokens,
                found.keyword + 2,
                found.semi,
                &variant.edits,
            ));
            let span = Span {
                start,
                end: self.out.len(),
            };
            if let Some(mutant) = self.mutants.get_mut(mutant) {
                mutant.text = Some(span);
                mutant.site = span;
            }
        }
    }

    /// Writes `text` as the own text of mutant `mutant`.
    fn own(&mut self, mutant: usize, text: &str) {
        let start = self.out.len();
        self.out.push_str(text);
        if let Some(found) = self.mutants.get_mut(mutant) {
            found.text = Some(Span {
                start,
                end: self.out.len(),
            });
        }
    }

    fn node(&mut self, index: usize) {
        let nodes = self.nodes;
        let Some(node) = nodes.get(index) else { return };
        let first = self.mutants.len();
        let start = self.out.len();
        let function = &node.function;
        let text = |span: Span| span.text(self.text).unwrap_or_default();
        match &node.edit {
            Edit::Binary { op, lhs, rhs, with } | Edit::Assign { op, lhs, rhs, with } => {
                let binary = matches!(node.edit, Edit::Binary { .. });
                if binary {
                    self.out.push('(');
                }
                for new in *with {
                    if self.removed() {
                        continue;
                    }
                    let new = if binary {
                        new.to_string()
                    } else {
                        format!("{new}=")
                    };
                    self.out.push_str("if ");
                    let mutant =
                        self.switch(node, format!("replace {op} with {new} in {function}"));
                    self.out.push_str(" { ");
                    let written = if binary {
                        format!("({}) {new} ({})", text(*lhs), text(*rhs))
                    } else {
                        format!("{} {new} {}", text(*lhs), text(*rhs))
                    };
                    self.own(mutant, &written);
                    self.out.push_str(" } else ");
                }
                self.last_branch(index);
                if binary {
                    self.out.push(')');
                }
            }
            Edit::Unary { .. } if self.removed() => {
                self.out.push('(');
                self.last_branch(index);
                self.out.push(')');
            }
            Edit::Unary { op, operand } => {
                self.out.push_str("(if ");
                let mutant = self.switch(node, format!("delete {op} in {function}"));
                self.out.push_str(" { ");
                self.own(mutant, text(*operand));
                self.out.push_str(" } else ");
                self.last_branch(index);
                self.out.push(')');
            }
            Edit::Literal { original, with } => {
                self.out.push('(');
                for new in with {
                    if self.removed() {
                        continue;
                    }
                    self.out.push_str("if ");
                    let mutant =
                        self.switch(node, format!("replace {original} with {new} in {function}"));
                    self.out.push_str(" { ");
                    self.own(mutant, new);
                    self.out.push_str(" } else ");
                }
                self.out.push_str("{ ");
                self.mutated(index);
                self.out.push_str(" })");
            }
            Edit::Delete if self.removed() => self.mutated(index),
            Edit::Delete => {
                self.out.push_str("if !");
                self.switch(node, format!("delete statement in {function}"));
                self.out.push_str(" { ");
                self.mutated(index);
                self.out.push_str(" }");
            }
            Edit::Guard => {
                self.out.push('(');
                for value in ["true", "false"] {
                    if self.removed() {
                        continue;
                    }
                    self.out.push_str("if ");
                    let mutant = self.switch(
                        node,
                        format!("replace match guard with {value} in {function}"),
                    );
                    self.out.push_str(" { ");
                    self.own(mutant, value);
                    self.out.push_str(" } else ");
                }
                self.last_branch(index);
                self.out.push(')');
            }
            Edit::Arm { guarded } if self.removed() => {
                if *guarded {
                    self.out.push('(');
                    self.mutated(index);
                    self.out.push(')');
                }
            }
            Edit::Arm { guarded } => {
                if *guarded {
                    self.out.push('(');
                    self.mutated(index);
                    self.out.push_str(") && !");
                } else {
                    self.out.push_str(" if !");
                }
                self.switch(node, format!("delete match arm in {function}"));
            }
            Edit::Value { ty, with } => {
                for value in with {
                    if self.removed() {
                        continue;
                    }
                    self.out.push_str(" if ");
                    let what = match ty {
                        Some(ty) => format!("replace {function} -> {ty} with {value}"),
                        None => format!("replace {function} with return"),
                    };
                    let mutant = self.switch(node, what);
                    self.out.push_str(" { ");
                    let written = if value.is_empty() {
                        "return;".to_string()
                    } else {
                        format!("return {value};")
                    };
                    self.own(mutant, &written);
                    self.out.push_str(" }");
                }
            }
            Edit::Use => self.out.push_str(" use super::__m;"),
            Edit::Constant { item, mixed } => self.siblings(*item, *mixed, node.cfg),
            Edit::Read {
                item,
                borrowed,
                indexed,
                prefix,
            } => {
                let found = self.constants.get(*item);
                // An indexed array is read through a reference, so that
                // no access copies it (plan 6.10).
                let through = *indexed && !borrowed && found.is_some_and(|item| item.array);
                let amp = if *borrowed || through { "&" } else { "" };
                let name = found.map_or("", |item| item.name.as_str());
                self.out.push('(');
                for id in self.ids.get(*item).cloned().unwrap_or_default() {
                    self.out.push_str(&format!(
                        "if __m({id}) {{ {amp}{prefix}__m{id}_{name} }} else "
                    ));
                }
                self.out.push_str("{ ");
                if through {
                    self.out.push('&');
                }
                self.mutated(index);
                self.out.push_str(" })");
            }
            Edit::Remote {
                target,
                borrowed,
                indexed,
            } => {
                let through = *indexed && !borrowed && target.array;
                let amp = if *borrowed || through { "&" } else { "" };
                self.out.push('(');
                for id in &target.ids {
                    self.out.push_str(&format!(
                        "if {}__m({id}) {{ {amp}{}__m{id}_{} }} else ",
                        target.switch, target.module, target.name
                    ));
                }
                self.out.push_str("{ ");
                if through {
                    self.out.push('&');
                }
                self.mutated(index);
                self.out.push_str(" })");
            }
            // Resolved or dropped before the writing.
            Edit::Outward { .. } => self.mutated(index),
        }
        let site = Span {
            start,
            end: self.out.len(),
        };
        for mutant in self.mutants.get_mut(first..).into_iter().flatten() {
            if mutant.site.end == 0 {
                mutant.site = site;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn copy(text: &str) -> String {
        rewrite(text, &Crate::default(), &Exclusions::default())
            .unwrap()
            .text
    }

    fn whats_in(text: &str) -> Vec<String> {
        rewrite(text, &Crate::default(), &Exclusions::default())
            .unwrap()
            .mutants
            .into_iter()
            .filter(|mutant| mutant.genre != Genre::Value)
            .map(|mutant| mutant.what)
            .collect()
    }

    /// The mutants of `body` in `fn f() { body }`, those of the genre
    /// `value` left out.
    fn whats(body: &str) -> Vec<String> {
        whats_in(&format!("fn f() {{ {body} }}"))
    }

    fn strings(list: &[&str]) -> Vec<String> {
        list.iter().map(|item| item.to_string()).collect()
    }

    // spec: none - phase plan E0, 6.10, table "Mutators", row `binary`:
    // `(if on(i) { a OP' b } else { ⟨a⟩ OP ⟨b⟩ })`, one `if` per
    // replacement; `<` → `<=`, `>`, `==`. Operands are written in
    // parentheses so that a replacement of another precedence keeps them.
    #[test]
    fn a_comparison_gets_three_replacements() {
        assert_eq!(
            copy("fn f(a: u32, b: u32) -> Flag { Flag(a < b) }"),
            "fn f(a: u32, b: u32) -> Flag { Flag((if __m(0) { (a) <= (b) } \
             else if __m(1) { (a) > (b) } else if __m(2) { (a) == (b) } else { a < b })) }"
        );
    }

    // spec: none - phase plan E0, 6.10, "Replacements of `binary` and
    // `assign`": `<=` → `<`, `>=`, `==` and `>`, the negation, which
    // `cargo-mutants` 27.1.0 listed and the equivalence check of A19a step
    // 7 found without a counterpart; `>=` mirrored.
    #[test]
    fn a_comparison_with_equality_is_also_negated() {
        assert_eq!(replacements("<="), ["<", ">=", "==", ">"]);
        assert_eq!(replacements(">="), [">", "<=", "==", "<"]);
        assert_eq!(replacements("<"), ["<=", ">", "=="]);
        assert_eq!(replacements(">"), [">=", "<", "=="]);
    }

    // spec: none - phase plan E0, 6.10, "Replacements of `binary` and
    // `assign`": "`==`↔`!=`; … `&&`↔`||`; `+` → `-`, `*`; `-` → `+`, `/`;
    // `*` → `+`, `/`; `/` → `*`, `%`; `%` → `/`, `+`; `&` → `|`, `^`; `|`
    // → `&`, `^`; `^` → `&`, `|`; `<<`↔`>>`"; no other operator has one.
    #[test]
    fn each_operator_has_the_replacements_of_the_plan() {
        for (op, expected) in [
            ("==", &["!="][..]),
            ("!=", &["=="]),
            ("&&", &["||"]),
            ("||", &["&&"]),
            ("+", &["-", "*"]),
            ("-", &["+", "/"]),
            ("*", &["+", "/"]),
            ("/", &["*", "%"]),
            ("%", &["/", "+"]),
            ("&", &["|", "^"]),
            ("|", &["&", "^"]),
            ("^", &["&", "|"]),
            ("<<", &[">>"]),
            (">>", &["<<"]),
            ("..", &[]),
        ] {
            assert_eq!(replacements(op), expected, "{op}");
        }
    }

    /// The copy of `text` with the mutants `removed` written back, the
    /// numbers of the mutants left and the count of the file.
    fn without(text: &str, removed: &[u32]) -> (String, Vec<u32>, u32) {
        let removed: BTreeSet<u32> = removed.iter().copied().collect();
        let found =
            rewrite_without(text, &Crate::default(), &Exclusions::default(), &removed).unwrap();
        let left = found.mutants.iter().map(|mutant| mutant.local).collect();
        (found.text, left, found.count)
    }

    // spec: none - phase plan E0, 6.10, "The build loop": the mutants an
    // error maps to "are removed (counted `unviable`, written back as the
    // original text)"; the others keep their numbers ("an edit renumbers
    // only the mutants of the edited file", "The switch"), and the file
    // keeps its count, so its bitset and every id stay as they were.
    #[test]
    fn a_mutant_written_back_leaves_its_text_out() {
        let compare = "fn f(a: u32, b: u32) -> Flag { Flag(a < b) }";
        assert_eq!(
            without(compare, &[1]),
            (
                "fn f(a: u32, b: u32) -> Flag { Flag((if __m(0) { (a) <= (b) } \
                 else if __m(2) { (a) == (b) } else { a < b })) }"
                    .to_string(),
                vec![0, 2],
                3
            )
        );
        assert_eq!(
            without(compare, &[0, 1, 2]).0,
            "fn f(a: u32, b: u32) -> Flag { Flag(({ a < b })) }"
        );
        let assign = "fn f(a: &mut u8, b: u8) -> N { *a += b; N }";
        assert_eq!(
            without(assign, &[0]).0,
            "fn f(a: &mut u8, b: u8) -> N { if __m(1) { *a -= b } \
             else if __m(2) { *a *= b } else { *a += b }; N }"
        );
        assert_eq!(
            without(assign, &[1, 2]).0,
            "fn f(a: &mut u8, b: u8) -> N { if !__m(0) { { *a += b }; } N }"
        );
        assert_eq!(
            without("fn f(a: bool) -> N { N(!a) }", &[0]),
            ("fn f(a: bool) -> N { N(({ !a })) }".to_string(), vec![], 1)
        );
        assert_eq!(
            without("fn f() -> N { N(5) }", &[0, 2]).0,
            "fn f() -> N { N((if __m(1) { 4 } else { 5 })) }"
        );
        assert_eq!(
            without("fn f() -> bool { g() }", &[0]).0,
            "fn f() -> bool { if __m(1) { return false; } g() }"
        );
        assert_eq!(
            without("fn f(x: u8) -> N { match x { 1 => N, _ => N } }", &[0]).0,
            "fn f(x: u8) -> N { match x { 1 => N, _ => N } }"
        );
        let guard = "fn f(x: u8, c: bool) -> N { match x { 1 if c => N, _ => N } }";
        assert_eq!(
            without(guard, &[2]).0,
            "fn f(x: u8, c: bool) -> N { match x { 1 if (if __m(0) { true } \
             else if __m(1) { false } else { (c) }) => N, _ => N } }"
        );
        assert_eq!(
            without(guard, &[0, 1, 2]).0,
            "fn f(x: u8, c: bool) -> N { match x { 1 if ({ (c) }) => N, _ => N } }"
        );
        let constant = "const LIMIT: usize = 64;\nfn f() -> N { N(LIMIT) }";
        assert_eq!(
            without(constant, &[1]),
            (
                format!(
                    "const LIMIT: usize = 64; {ALLOW} const __m0_LIMIT: usize = 65; \
                     {ALLOW} const __m2_LIMIT: usize = 0;\n\
                     fn f() -> N {{ N((if __m(0) {{ __m0_LIMIT }} \
                     else if __m(2) {{ __m2_LIMIT }} else {{ LIMIT }})) }}"
                ),
                vec![0, 2],
                3
            )
        );
    }

    // spec: none - phase plan E0, 6.10, "Tests": "including nesting
    // (`a + b * c` gives the text with both sites)"; ⟨x⟩ is the mutated
    // text of x, the replacements use the original.
    #[test]
    fn nested_sites_are_both_written() {
        assert_eq!(
            copy("fn f(a: u8, b: u8, c: u8) -> N { N(a + b * c) }"),
            "fn f(a: u8, b: u8, c: u8) -> N { N((if __m(0) { (a) - (b * c) } \
             else if __m(1) { (a) * (b * c) } else { a + (if __m(2) { (b) + (c) } \
             else if __m(3) { (b) / (c) } else { b * c }) })) }"
        );
    }

    // spec: none - phase plan E0, 6.10, rows `assign` and `delete`: `if
    // on(i) { a OP'= b } else { ⟨a⟩ OP= ⟨b⟩ }`, and `if !on(i) { stmt }`
    // for a statement that is an assignment.
    #[test]
    fn a_compound_assignment_is_replaced_and_deleted() {
        assert_eq!(
            copy("fn f(a: &mut u8, b: u8) -> N { *a += b; N }"),
            "fn f(a: &mut u8, b: u8) -> N { if !__m(0) { if __m(1) { *a -= b } \
             else if __m(2) { *a *= b } else { *a += b }; } N }"
        );
    }

    // spec: none - phase plan E0, 6.10, row `unary`: `(if on(i) { a } else
    // { OP ⟨a⟩ })`.
    #[test]
    fn a_negation_is_left_out() {
        assert_eq!(
            copy("fn f(a: bool) -> N { N(!a) }"),
            "fn f(a: bool) -> N { N((if __m(0) { a } else { !a })) }"
        );
    }

    // spec: none - phase plan E0, 6.10, rows `guard`, `arm`, `binary`,
    // `unary` and `literal`, and "Rules of `literal`": "the minus itself
    // belongs to `unary`". Where two edits cover the same text, the guard
    // holds the arm, the arm the operator, and the minus the literal; these
    // are the only kinds of edit whose texts coincide in the workspace.
    #[test]
    fn edits_of_the_same_text_nest_guard_arm_operator_literal() {
        let guard = |g: &str| {
            format!("fn f(x: u8, a: i8, c: bool) -> N {{ match x {{ 1 if {g} => N, _ => N }} }}")
        };
        let wrapped = |inner: &str, arm: u32| {
            guard(&format!(
                "(if __m(0) {{ true }} else if __m(1) {{ false }} else {{ ({inner}) && !__m({arm}) }})"
            ))
        };
        assert_eq!(
            copy(&guard("a < 2")),
            wrapped(
                "(if __m(2) { (a) <= (2) } else if __m(3) { (a) > (2) } \
                 else if __m(4) { (a) == (2) } else { a < (if __m(5) { 3 } \
                 else if __m(6) { 1 } else if __m(7) { 0 } else { 2 }) })",
                8
            )
        );
        assert_eq!(
            copy(&guard("!c")),
            wrapped("(if __m(2) { c } else { !c })", 3)
        );
        assert_eq!(
            copy("fn f() -> N { N(-5) }"),
            "fn f() -> N { N((if __m(0) { 5 } else { (if __m(1) { -4 } \
             else if __m(2) { -6 } else if __m(3) { 0 } else { -5 }) })) }"
        );
    }

    // spec: none - phase plan E0, 6.10, row `literal`: `(if on(i) { n+1 }
    // else if on(j) { n−1 } else if on(k) { 0 } else { n })`.
    #[test]
    fn a_literal_gets_three_values() {
        assert_eq!(
            copy("fn f() -> N { N(5) }"),
            "fn f() -> N { N((if __m(0) { 6 } else if __m(1) { 4 } \
             else if __m(2) { 0 } else { 5 })) }"
        );
    }

    // spec: none - phase plan E0, 6.10, row `value`: `if on(i) { return V;
    // }` before the first statement, one id per value; `bool` → `true`,
    // `false`.
    #[test]
    fn a_function_returns_each_value_at_once() {
        assert_eq!(
            copy("fn f() -> bool { g() }"),
            "fn f() -> bool { if __m(0) { return true; } if __m(1) { return false; } g() }"
        );
    }

    // spec: none - phase plan E0, 6.10, rows `value` and `delete`: no
    // return type → `return;`; a call statement → `if !on(i) { stmt }`.
    #[test]
    fn a_call_statement_is_deleted() {
        assert_eq!(
            copy("fn f() { g(); }"),
            "fn f() { if __m(0) { return; } if !__m(1) { g(); } }"
        );
    }

    // spec: none - phase plan E0, 6.10, row `arm`: an arm of a `match` that
    // has a `_ =>` arm becomes `pat if !on(i) => ..`; the `_` arm itself is
    // not one.
    #[test]
    fn an_arm_is_switched_off() {
        assert_eq!(
            copy("fn f(x: u8) -> N { match x { 1 => N, _ => N } }"),
            "fn f(x: u8) -> N { match x { 1 if !__m(0) => N, _ => N } }"
        );
    }

    // spec: none - phase plan E0, 6.10, rows `guard` and `arm`: `pat if g
    // =>` becomes `pat if (if on(i) { true } else if on(j) { false } else
    // { ⟨g⟩ }) =>`, and with a `_` arm also `g && !on(k)`.
    #[test]
    fn a_guard_is_replaced_and_its_arm_switched_off() {
        assert_eq!(
            copy("fn f(x: u8, c: bool) -> N { match x { 1 if c => N, _ => N } }"),
            "fn f(x: u8, c: bool) -> N { match x { 1 if (if __m(0) { true } \
             else if __m(1) { false } else { (c) && !__m(2) }) => N, _ => N } }"
        );
    }

    // spec: none - phase plan E0, 6.10, "Mutators": "a long left-nested
    // chain (`a + b + c + …` of m terms gives O(m²) text); it is tested
    // with 50 terms". Site k of the chain joins terms 0..=k and writes
    // them in each of its two replacements; the else branches write each
    // term once: Σ_{k=1}^{49} 2(k+1) + 50 = 2598, and once in the
    // signature.
    #[test]
    fn a_chain_of_fifty_terms_stays_quadratic() {
        let terms = vec!["tt"; 50].join(" + ");
        let text = copy(&format!("fn f(tt: u32) -> N {{ N({terms}) }}"));
        assert_eq!(text.matches("tt").count(), 2599);
        assert!(text.len() < 20_000, "{}", text.len());
    }

    // spec: none - phase plan E0, 6.10, "Where nothing is mutated":
    // parameters of closures (so `|` is no operator), `||` as the empty
    // parameter list, prefix `&&`, types, `&a`, `*a`, ranges, `?`,
    // labels, closures returning blocks, `x.0`, `unsafe` blocks; none of
    // these is a statement that is a call or an assignment.
    #[test]
    fn places_that_are_no_operator_give_no_mutant() {
        for body in [
            "let g = |a| a;",
            "let g = || a;",
            "let r = &&a;",
            "let v: Vec<u8> = w;",
            "let r = &a; let s = *a;",
            "let r = a..b; let s = a..=b; let t = ..b; let u = a..;",
            "let v = f()?;",
            "'outer: loop { break 'outer; }",
            "let g = |a| -> u8 { a }; let h = |a| { a };",
            "let y = x.0; let z = x.0.1;",
            "let y = unsafe { a + 1 };",
            "let Some(a) = x else { return };",
            "if let Some(a) = x && let Some(b) = y {}",
            "name!(a + b);",
            "match x { 1 | 2 => a, -1 => b }",
        ] {
            assert_eq!(whats(body), Vec::<String>::new(), "{body}");
        }
    }

    // spec: none - phase plan E0, 6.10, "Tests": "`(x as u8) < 5` read as a
    // comparison of a cast".
    #[test]
    fn a_comparison_of_a_cast_is_a_comparison() {
        assert_eq!(
            whats("let c = (x as u8) < 5;"),
            strings(&[
                "replace < with <= in f",
                "replace < with > in f",
                "replace < with == in f",
                "replace 5 with 6 in f",
                "replace 5 with 4 in f",
                "replace 5 with 0 in f",
            ])
        );
    }

    // spec: none - Rust Reference, `[expr.if]`/`[expr.struct]`: a struct
    // expression is not allowed as the condition of `if`, so `b {}` is a
    // path and a block; after the `if` the struct expression stands.
    #[test]
    fn the_condition_of_an_if_holds_no_struct_literal() {
        assert_eq!(
            whats("if a < b {} let s = S { x: 1 };"),
            strings(&[
                "replace < with <= in f",
                "replace < with > in f",
                "replace < with == in f",
                "replace 1 with 2 in f",
                "replace 1 with 0 in f",
            ])
        );
    }

    // spec: none - phase plan E0, 6.10: "the `&&` that joins the conditions
    // of a `let` chain ... the scrutinees `x` and `y` are mutated as
    // expressions, the patterns are not".
    #[test]
    fn the_scrutinees_of_a_let_chain_are_mutated() {
        assert_eq!(
            whats("if let Some(a) = p(i + 1) && let Some(b) = q(j - 2) {}"),
            strings(&[
                "replace + with - in f",
                "replace + with * in f",
                "replace 1 with 2 in f",
                "replace 1 with 0 in f",
                "replace - with + in f",
                "replace - with / in f",
                "replace 2 with 3 in f",
                "replace 2 with 1 in f",
                "replace 2 with 0 in f",
            ])
        );
    }

    // spec: none - phase plan E0, 6.10, "Where nothing is mutated": array
    // lengths, const generic arguments; `[0u8; 4]` keeps its 4,
    // `f::<4>()` its 4; the element and the call are mutated.
    #[test]
    fn lengths_and_const_arguments_are_not_mutated() {
        assert_eq!(
            whats("let a = [0u8; 4]; f::<4>();"),
            strings(&["replace 0u8 with 1u8 in f", "delete statement in f"])
        );
    }

    // spec: none - phase plan E0, 6.10: "`if let .. else`" and the
    // statements in both branches.
    #[test]
    fn both_branches_of_an_if_let_are_mutated() {
        assert_eq!(
            whats("if let Some(a) = x { g(a); } else { h(); }"),
            strings(&["delete statement in f", "delete statement in f"])
        );
    }

    // spec: none - phase plan E0, 6.10: "the `delete` of an assignment to a
    // local declared by `let x;` without initialiser in the same function"
    // is not made (E0381); an initialised local's assignment is.
    #[test]
    fn an_assignment_to_a_late_local_is_not_deleted() {
        assert_eq!(
            whats("let x; if c { x = 1; } else { x = 2; }"),
            strings(&[
                "replace 1 with 2 in f",
                "replace 1 with 0 in f",
                "replace 2 with 3 in f",
                "replace 2 with 1 in f",
                "replace 2 with 0 in f",
            ])
        );
        assert_eq!(
            whats("let mut y = a; y = b;"),
            strings(&["delete statement in f"])
        );
    }

    // spec: none - phase plan E0, 6.10, rules of `literal`: "no `n+1` when
    // `n` is the largest value of its suffix type (`255u8`); no `n−1` and
    // no `0` for 0; for 1, `n−1` only (it is 0); a signed literal `-n`
    // gets `−n+1`, `−n−1` (not below the minimum of its suffix type, so
    // not for `-128i8`) and `0`, and the minus itself belongs to `unary`".
    // For `-1`, `−n+1` is 0, which is not offered twice.
    #[test]
    fn the_literal_rules_hold_at_their_bounds() {
        assert_eq!(
            whats("g(255u8);"),
            strings(&[
                "delete statement in f",
                "replace 255u8 with 254u8 in f",
                "replace 255u8 with 0u8 in f",
            ])
        );
        assert_eq!(
            whats("let a = -128i8;"),
            strings(&[
                "delete - in f",
                "replace -128i8 with -127i8 in f",
                "replace -128i8 with 0i8 in f",
            ])
        );
        assert_eq!(
            whats("let a = 1;"),
            strings(&["replace 1 with 2 in f", "replace 1 with 0 in f"])
        );
        assert_eq!(whats("let a = 0;"), strings(&["replace 0 with 1 in f"]));
        assert_eq!(
            whats("let a = -1;"),
            strings(&[
                "delete - in f",
                "replace -1 with 0 in f",
                "replace -1 with -2 in f"
            ])
        );
        assert_eq!(whats("let a = 1.5; let b = 2f32;"), Vec::<String>::new());
    }

    // spec: none - phase plan E0, 6.10, "Where nothing is mutated": `unsafe`
    // blocks and the bodies of `unsafe fn`, `const fn` bodies, items whose
    // `cfg` is false on H (`windows`, `not(unix)`, a `target_os` other than
    // `macos`), test code.
    #[test]
    fn unsafe_const_foreign_and_test_functions_give_no_mutant() {
        for text in [
            "unsafe fn f(a: u8) -> u8 { a + 1 }",
            "const fn f(a: u8) -> u8 { a + 1 }",
            "#[cfg(windows)]\nfn f(a: u8) -> u8 { a + 1 }",
            "#[cfg(not(unix))]\nfn f(a: u8) -> u8 { a + 1 }",
            "#[cfg(target_os = \"linux\")]\nfn f(a: u8) -> u8 { a + 1 }",
            "#[cfg(all(unix, target_arch = \"x86_64\"))]\nfn f(a: u8) -> u8 { a + 1 }",
            "#[test]\nfn f() { g(1); }",
            "#[cfg(test)]\nmod tests { fn f() { g(1); } }",
            "fn f() { #[cfg(windows)] g(1); }",
        ] {
            let found = rewrite(text, &Crate::default(), &Exclusions::default()).unwrap();
            let left: Vec<_> = found
                .mutants
                .iter()
                .filter(|mutant| mutant.genre != Genre::Value)
                .collect();
            assert!(left.is_empty(), "{text}: {left:?}");
        }
    }

    // spec: none - phase plan E0, 6.10: "other `cfg` predicates are
    // mutated, and their unreached mutants are counted under `cfg`"; a
    // predicate true on H is no predicate at all.
    #[test]
    fn a_cfg_of_unknown_value_marks_its_mutants() {
        let found = rewrite(
            "#[cfg(feature = \"x\")]\nfn f() { g(); }\n#[cfg(target_os = \"macos\")]\nfn h() { g(); }",
            &Crate::default(),
            &Exclusions::default(),
        )
        .unwrap();
        let marks: Vec<(String, bool)> = found
            .mutants
            .iter()
            .map(|mutant| (mutant.what.clone(), mutant.cfg))
            .collect();
        assert_eq!(
            marks,
            vec![
                ("replace f with return".to_string(), true),
                ("delete statement in f".to_string(), true),
                ("replace h with return".to_string(), false),
                ("delete statement in h".to_string(), false),
            ]
        );
    }

    // spec: none - phase plan E0, 6.10: no mutant where `cfg` is false on
    // H; the attributes between the `cfg` and its item belong to the item.
    #[test]
    fn a_cfg_reaches_its_item_past_the_attributes_that_follow_it() {
        assert_eq!(
            whats_in(
                "#[cfg(windows)]\n#[inline]\nfn f() { g(); }\n\
                 #[cfg(windows)]\n#[must_use]\n#[inline]\nfn h() { g(); }"
            ),
            Vec::<String>::new()
        );
    }

    // spec: none - phase plan E0, 6.10: no mutant where `cfg` is false on
    // H; an item without a body ends at its `;`, and the next item is
    // mutated (its mutant of the genre `value` left out by `whats_in`).
    #[test]
    fn a_cfg_item_ends_at_its_semicolon() {
        assert_eq!(
            whats_in("#[cfg(windows)]\nconst C: u8 = 1;\nfn g() { h(); }"),
            strings(&["delete statement in g"])
        );
    }

    // spec: none - phase plan E0, 6.10, genre `constant`: no mutant where
    // `cfg` is false on H, and a read of a constant that gets no mutant
    // stays as it is written.
    #[test]
    fn a_read_of_a_constant_without_a_mutant_stays_as_written() {
        assert_eq!(
            copy("#[cfg(windows)]\nconst C: u8 = 1;\nfn g() { h(C); }"),
            "#[cfg(windows)]\nconst C: u8 = 1;\nfn g() { if __m(0) { return; } if !__m(1) { h(C); } }"
        );
    }

    // spec: none - phase plan E0, 6.10: no mutant where `cfg` is false on
    // H; braces and `;` inside the signature do not end the item.
    #[test]
    fn a_cfg_item_ends_at_its_body_not_inside_its_signature() {
        assert_eq!(
            whats_in("#[cfg(windows)]\nfn f(a: [u8; { 1 }]) { g(); }"),
            Vec::<String>::new()
        );
    }

    // spec: none - phase plan E0, 6.10, table "Mutators", row `value`: the
    // written return type decides the values, and the mutant's place is
    // the function's name; generics with parentheses, `->` and `>>` in
    // them end at their last `>`.
    #[test]
    fn the_return_type_is_read_past_generics_and_the_name_is_the_place() {
        let found = rewrite(
            "pub(crate) fn g<F: Fn(u8) -> Vec<u8>, G: Into<Vec<Vec<u8>>>>(f: F, h: G) -> bool {\n    \
             true\n}",
            &Crate::default(),
            &Exclusions::default(),
        )
        .unwrap();
        let values: Vec<(String, usize, usize)> = found
            .mutants
            .iter()
            .filter(|mutant| mutant.genre == Genre::Value)
            .map(|mutant| (mutant.what.clone(), mutant.line, mutant.column))
            .collect();
        assert_eq!(
            values,
            vec![
                ("replace g -> bool with true".to_string(), 1, 15),
                ("replace g -> bool with false".to_string(), 1, 15),
            ]
        );
    }

    // spec: none - phase plan E0, 6.10, "Values of `value`": the return
    // type is read after the generics, which end at the `>` that closes the
    // first `<`, counting `>>` as two, and the body takes no other mutant.
    #[test]
    fn generics_end_at_the_angle_that_closes_the_first() {
        assert_eq!(
            whats_in("fn g<T: Into<u8>, U: Into<Vec<u8>>, F: Fn(u8)>(f: F) -> bool {}"),
            Vec::<String>::new()
        );
        let values: Vec<String> = rewrite(
            "fn g<T: Into<u8>, U: Into<Vec<u8>>, F: Fn(u8)>(f: F) -> bool {}",
            &Crate::default(),
            &Exclusions::default(),
        )
        .unwrap()
        .mutants
        .into_iter()
        .map(|mutant| mutant.what)
        .collect();
        assert_eq!(
            values,
            strings(&[
                "replace g -> bool with true",
                "replace g -> bool with false"
            ])
        );
    }

    // spec: none - phase plan E0, 6.10: the rewriting reads text that
    // compiles; a function whose generics never close is not read as one
    // and gets no mutant, rather than a scan past the end of the file.
    #[test]
    fn a_function_whose_generics_never_close_gets_no_mutant() {
        assert_eq!(whats_in("fn g<T { h(); }"), Vec::<String>::new());
    }

    // spec: none - phase plan E0, 6.10: a `cfg` predicate has three values
    // on H (`macos` on `aarch64`, a `unix`): true, false, or not known
    // here; `all`, `any` and `not` combine them as the Rust Reference,
    // `[cfg.syntax]`, defines; `test` is the value given. Reading ends
    // after the predicate.
    #[test]
    fn a_predicate_has_its_value_on_h_and_ends_after_itself() {
        let eval = |text: &str, test: bool| {
            let words: Vec<&str> = text.split_whitespace().collect();
            let mut at = 0;
            (predicate(&words, &mut at, test), at)
        };
        let macos = "target_os = \"macos\"";
        for (text, test, expected) in [
            (format!("all ( unix , {macos} ) ;"), false, (Some(true), 8)),
            (
                "all ( unix , windows ) ;".to_string(),
                false,
                (Some(false), 6),
            ),
            (
                "all ( unix , feature = \"x\" ) ;".to_string(),
                false,
                (None, 8),
            ),
            (
                "any ( windows , unix ) ;".to_string(),
                false,
                (Some(true), 6),
            ),
            (
                "any ( windows , target_family = \"windows\" ) ;".to_string(),
                false,
                (Some(false), 8),
            ),
            (
                "any ( windows , feature = \"x\" ) ;".to_string(),
                false,
                (None, 8),
            ),
            ("not ( unix ) ;".to_string(), false, (Some(false), 4)),
            ("not ( feature = \"x\" ) ;".to_string(), false, (None, 6)),
            (
                "target_arch = \"aarch64\" ;".to_string(),
                false,
                (Some(true), 3),
            ),
            (
                "target_arch = \"x86_64\" ;".to_string(),
                false,
                (Some(false), 3),
            ),
            (
                "target_family = \"unix\" ;".to_string(),
                false,
                (Some(true), 3),
            ),
            ("test ;".to_string(), true, (Some(true), 1)),
            ("test ;".to_string(), false, (Some(false), 1)),
        ] {
            assert_eq!(eval(&text, test), expected, "{text} {test}");
        }
    }

    // spec: none - phase plan E0, 6.10, "Rules of `literal`": the range of
    // each suffix type, H's `usize` and `isize` of 64 bits; the bounds are
    // those of the standard library.
    #[test]
    fn each_integer_type_has_the_bounds_of_the_standard_library() {
        let signed = |max: u128, min: i128| (Some(max), Some(min.unsigned_abs()));
        for (suffix, expected) in [
            ("u8", (Some(u8::MAX.into()), None)),
            ("u16", (Some(u16::MAX.into()), None)),
            ("u32", (Some(u32::MAX.into()), None)),
            ("u64", (Some(u64::MAX.into()), None)),
            ("usize", (Some(u64::MAX.into()), None)),
            ("u128", (Some(u128::MAX), None)),
            ("i8", signed(127, i8::MIN.into())),
            ("i16", signed(32_767, i16::MIN.into())),
            ("i32", signed(2_147_483_647, i32::MIN.into())),
            ("i64", signed(9_223_372_036_854_775_807, i64::MIN.into())),
            ("isize", signed(9_223_372_036_854_775_807, i64::MIN.into())),
            ("i128", signed(i128::MAX.unsigned_abs(), i128::MIN)),
            ("f64", (None, None)),
        ] {
            assert_eq!(bounds(suffix), expected, "{suffix}");
        }
    }

    // spec: none - phase plan E0, 6.10: "macro invocations (the tokens of
    // `name!(..)` are not parsed)"; a function written inside a macro is
    // not rewritten either, since its text is the macro's.
    #[test]
    fn a_function_inside_a_macro_is_not_rewritten() {
        let text = "macro_rules! m { () => { fn f() { g(); } } }\nm! { fn h() { g(); } }";
        assert_eq!(copy(text), text);
    }

    // spec: none - phase plan E0, 6.10, "Excluded, list committed" (A16,
    // unchanged): rows of kind `function` and `trait`.
    #[test]
    fn excluded_functions_give_no_mutant() {
        let exclusions = Exclusions::parse(
            "kind\tpattern\treason\nfunction\tmain\tthe entry point is run by tests of the program\n\
             trait\tDisplay\tthe text of a value is checked where it is shown",
        )
        .unwrap();
        let text = "fn main() { g(); }\nimpl fmt::Display for S { fn fmt(&self) -> u8 { 1 } }";
        let found = rewrite(text, &Crate::default(), &exclusions).unwrap();
        assert_eq!(found.mutants, Vec::new());
        assert_eq!(found.text, text);
    }

    // spec: none - phase plan E0, 6.10, "Excluded, list committed": a row
    // of kind `trait` excludes the functions inside an impl of that trait,
    // not a function that follows the impl.
    #[test]
    fn a_function_after_an_excluded_impl_is_mutated() {
        let exclusions = Exclusions::parse(
            "kind\tpattern\treason\n\
             trait\tDisplay\tthe text of a value is checked where it is shown",
        )
        .unwrap();
        let text = "impl fmt::Display for S { fn fmt(&self) { g(); } }\nfn after() { g(); }";
        let found = rewrite(text, &Crate::default(), &exclusions).unwrap();
        let whats: Vec<String> = found
            .mutants
            .into_iter()
            .filter(|mutant| mutant.genre != Genre::Value)
            .map(|mutant| mutant.what)
            .collect();
        assert_eq!(whats, strings(&["delete statement in after"]));
    }

    // spec: none - phase plan E0, 6.10: "macro invocations (the tokens of
    // `name!(..)` are not parsed)"; a constant written inside one is the
    // macro's text and gets no mutant, though a function reads it.
    #[test]
    fn a_constant_inside_a_macro_gets_no_mutant() {
        assert_eq!(
            constants("m! { const C: u8 = 5; }\nfn f() -> N { N(C) }"),
            Vec::new()
        );
    }

    // spec: none - phase plan E0, 6.10: "macro invocations (the tokens of
    // `name!(..)` are not parsed)", and test code is not mutated; a
    // constant in a module written inside a macro or in test code is not
    // an item that reads in other files may name, while one in an
    // ordinary module is.
    #[test]
    fn constants_in_macros_and_test_code_are_not_exported() {
        let exported = |text: &str| -> Vec<String> {
            analyse(text, &Crate::default(), &Exclusions::default())
                .unwrap()
                .exports()
                .into_iter()
                .map(|export| export.name)
                .collect()
        };
        assert_eq!(exported("mod a { pub const C: u8 = 5; }"), ["C"]);
        assert_eq!(
            exported("m! { mod a { pub const C: u8 = 5; } }"),
            Vec::<String>::new()
        );
        assert_eq!(
            exported("#[cfg(test)]\nmod t { pub const C: u8 = 5; }"),
            Vec::<String>::new()
        );
    }

    // spec: none - Rust Reference, `[attributes]`: an inner attribute is
    // written `#![..]`; a macro call first in a body (`m!(..)`) is not
    // one, so the inserted return comes before it, and the call itself is
    // not mutated (phase plan E0, 6.10, "macro invocations").
    #[test]
    fn a_macro_call_first_in_a_body_is_not_an_inner_attribute() {
        assert_eq!(
            copy("fn f() { m!(x); g(); }"),
            "fn f() { if __m(0) { return; } m!(x); if !__m(1) { g(); } }"
        );
    }

    // spec: none - the module of a file holds `__m`; a module written
    // inside the file is a scope of its own, so it imports `__m` from its
    // parent (Rust Reference, `[items.use]`, `[paths.qualifiers.super]`).
    #[test]
    fn an_inline_module_imports_the_switch() {
        assert_eq!(
            copy("mod a {\n    #![allow(x)]\n    fn f() { g(); }\n}"),
            "mod a {\n    #![allow(x)] use super::__m;\n    \
             fn f() { if __m(0) { return; } if !__m(1) { g(); } }\n}"
        );
    }

    // spec: none - Rust Reference, `[expr.block]` and `[stmt.expr]`: "An
    // expression that consists of only a block expression or control flow
    // expression, if used in a context where a statement is permitted, is
    // treated as an expression that ends the statement". Inside the
    // copy's `{ ... }` branch, an original expression that begins with
    // `unsafe { .. }` or `if .. { .. } else { .. }` would end there and the
    // operator after it would not parse (found on
    // `tools/testrt/src/bin/limit_probe.rs:90` by the first full run of
    // A19a step 7b), so that branch writes it in parentheses, with every
    // mutant and with every mutant written back.
    #[test]
    fn an_expression_that_begins_with_a_block_stays_one_expression() {
        let unsafe_first =
            "fn f(p: i32) -> bool {\n    if unsafe { g(p) } == 0 { h() } else { k() }\n}\n";
        let if_first = "fn f(p: bool) -> u8 {\n    let x = if p { 1 } else { 2 } + 3;\n    x\n}\n";
        for (text, fragment) in [
            (unsafe_first, "{ (unsafe { g(p) } == "),
            (if_first, "{ (if p { "),
        ] {
            let all = rewrite(text, &Crate::default(), &Exclusions::default()).unwrap();
            assert!(all.text.contains(fragment), "{}", all.text);
            let every: BTreeSet<u32> = (0..all.count).collect();
            let none =
                rewrite_without(text, &Crate::default(), &Exclusions::default(), &every).unwrap();
            assert!(none.text.contains(fragment), "{}", none.text);
        }
    }

    // spec: none - each mutant of the copy is named by its place in the
    // original text, its genre and what changes (phase plan E0, 6.10, "What
    // stays from A16": `<file>:<line>:<column>: <genre>: <what>`), and
    // knows the text it adds in the copy (for "The build loop").
    #[test]
    fn a_mutant_knows_its_place_in_both_texts() {
        let found = rewrite(
            "fn f() -> N {\n    N(a < b)\n}",
            &Crate::default(),
            &Exclusions::default(),
        )
        .unwrap();
        let first = &found.mutants[0];
        assert_eq!(
            (first.local, first.genre, first.line, first.column),
            (0, Genre::Binary, 2, 9)
        );
        assert_eq!(
            first.text.and_then(|text| text.text(&found.text)),
            Some("(a) <= (b)")
        );
        assert_eq!(
            found.mutants[2].site.text(&found.text),
            Some(
                "(if __m(0) { (a) <= (b) } else if __m(1) { (a) > (b) } \
                 else if __m(2) { (a) == (b) } else { a < b })"
            )
        );
        let ids: Vec<u32> = found.mutants.iter().map(|mutant| mutant.local).collect();
        assert_eq!(ids, vec![0, 1, 2]);
    }

    /// Every `.rs` file below `crates/` and `tools/`, by path from the
    /// root of the workspace.
    fn workspace_files() -> Vec<(String, String)> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut pending = vec!["crates".to_string(), "tools".to_string()];
        let mut found = Vec::new();
        while let Some(directory) = pending.pop() {
            for entry in std::fs::read_dir(root.join(&directory)).unwrap() {
                let entry = entry.unwrap();
                let name = entry.file_name().into_string().unwrap();
                let path = format!("{directory}/{name}");
                if entry.file_type().unwrap().is_dir() {
                    if name != "target" && !name.starts_with('.') {
                        pending.push(path);
                    }
                } else if name.ends_with(".rs") {
                    found.push((path, std::fs::read_to_string(entry.path()).unwrap()));
                }
            }
        }
        found.sort();
        found
    }

    // spec: none - phase plan E0, 6.10: a body the parser cannot read is an
    // error naming its line and column (1-based), never a file left quietly
    // without mutants; text the item reader cannot read is one too.
    #[test]
    fn unreadable_text_is_an_error_with_its_place() {
        let plain = Crate::default();
        let none = Exclusions::default();
        let error = rewrite("fn f() {\n    a + ;\n}\n", &plain, &none).unwrap_err();
        assert!(error.starts_with("2:9: "), "{error}");
        let error = rewrite("fn f() {\n", &plain, &none).unwrap_err();
        assert!(error.starts_with("the "), "{error}");
    }

    // spec: none - phase plan E0, 6.10, "Where nothing is mutated": "it is
    // written over the tokens of `testkit::rustlex` ... and it parses
    // function bodies only"; a body it cannot read would leave its file
    // without mutants, so every body of the workspace must be read.
    #[test]
    fn every_file_of_the_workspace_is_read() {
        let files = workspace_files();
        assert!(files.len() > 100, "{}", files.len());
        let failures: Vec<String> = files
            .iter()
            .filter_map(|(path, text)| {
                rewrite(text, &Crate::default(), &Exclusions::default())
                    .err()
                    .map(|error| format!("{path}:{error}"))
            })
            .collect();
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    // spec: none - phase plan E0, 6.10, "Values of `value`, by the written
    // return type", one case per type named there, in its order.
    #[test]
    fn each_written_type_has_its_values() {
        let plain = Crate::default();
        let cases: &[(&str, &[&str])] = &[
            ("", &[""]),
            ("()", &[""]),
            ("bool", &["true", "false"]),
            ("u32", &["0", "1"]),
            ("usize", &["0", "1"]),
            ("i64", &["0", "1", "-1"]),
            ("f64", &["0.0", "1.0"]),
            ("String", &["String::new()", "\"xyzzy\".into()"]),
            ("&str", &["\"\"", "\"xyzzy\""]),
            ("&'static str", &["\"\"", "\"xyzzy\""]),
            ("&[u8]", &["&[]"]),
            ("&mut [u8]", &["&mut []"]),
            ("Vec<u8>", &["Vec::new()", "vec![0]"]),
            ("Box<bool>", &["Box::new(true)", "Box::new(false)"]),
            ("Rc<u8>", &["Rc::new(0)", "Rc::new(1)"]),
            ("Arc<u8>", &["Arc::new(0)", "Arc::new(1)"]),
            ("(u8, bool)", &["(0, true)"]),
            ("(u8, Thing)", &[]),
            ("Option<bool>", &["None", "Some(true)", "Some(false)"]),
            ("Option<Thing>", &["None"]),
            ("Result<u8, E>", &["Ok(0)", "Ok(1)"]),
            ("Result<(), String>", &["Ok(())"]),
            ("io::Result<bool>", &["Ok(true)", "Ok(false)"]),
            ("impl Iterator<Item = u8> + '_", &[]),
            ("Option<impl Iterator<Item = u8>>", &["None"]),
            ("HashMap<u8, u8>", &["Default::default()"]),
            ("std::collections::BTreeSet<u8>", &["Default::default()"]),
            ("VecDeque<u8>", &["Default::default()"]),
            ("PathBuf", &["Default::default()"]),
            ("Thing", &[]),
            ("Self", &[]),
            ("&Thing", &[]),
            ("!", &[]),
            ("impl fmt::Display", &[]),
            (
                "ExitCode",
                &[
                    "std::process::ExitCode::SUCCESS",
                    "std::process::ExitCode::FAILURE",
                ],
            ),
            (
                "std::process::ExitCode",
                &[
                    "std::process::ExitCode::SUCCESS",
                    "std::process::ExitCode::FAILURE",
                ],
            ),
            ("[u8; 4]", &["[0; 4]", "[1; 4]"]),
            ("[(&str, bool); N]", &["[(\"\", true); N]"]),
            ("[bool; 2 * N]", &["[true; 2 * N]", "[false; 2 * N]"]),
            (
                "[Option<u8>; 2]",
                &["[None; 2]", "[Some(0); 2]", "[Some(1); 2]"],
            ),
            ("[String; 2]", &[]),
            ("[Vec<u8>; 2]", &[]),
            ("[Thing; 2]", &[]),
            // A parenthesised type is the type; a tuple of one keeps its
            // comma.
            ("(bool)", &["true", "false"]),
            ("(bool,)", &["(true,)"]),
            ("Option<!>", &["None"]),
            // The length of an array is read to its own `]`, past groups.
            ("[u8; 4", &[]),
            ("[u8; (2)]", &["[0; ( 2 )]", "[1; ( 2 )]"]),
            (
                "[u8; [[1, 2][0], 3][1]]",
                &[
                    "[0; [ [ 1 , 2 ] [ 0 ] , 3 ] [ 1 ]]",
                    "[1; [ [ 1 , 2 ] [ 0 ] , 3 ] [ 1 ]]",
                ],
            ),
            // Every bound of `impl` is read, lifetimes too.
            ("Option<impl Copy + Send>", &["None"]),
            ("Option<impl Copy + 'static>", &["None"]),
            // A path from the root, a qualified path, and the arguments of
            // the last segment only; lifetimes and `Name =` are skipped.
            (
                "::std::process::ExitCode",
                &[
                    "std::process::ExitCode::SUCCESS",
                    "std::process::ExitCode::FAILURE",
                ],
            ),
            ("Option< <T as Tr>::Out>", &["None"]),
            (
                "T<u8>::Option<bool>",
                &["None", "Some(true)", "Some(false)"],
            ),
            (
                "Option<'static, bool>",
                &["None", "Some(true)", "Some(false)"],
            ),
            (
                "Option<Item = bool>",
                &["None", "Some(true)", "Some(false)"],
            ),
        ];
        for (ty, expected) in cases {
            assert_eq!(values(ty, None, &plain), strings(expected), "{ty}");
        }
    }

    // spec: none - phase plan E0, 6.10: "`Self` or a named type →
    // `Default::default()` only when the type is declared in the same crate
    // with `Default` in its `#[derive(..)]` or with an `impl Default for`
    // it"; and `vec![V]` is `alloc::vec![V]` in a `no_std` crate that has
    // `extern crate alloc`, none in one without; so are the other values
    // of `alloc`'s types, which a `no_std` prelude does not name.
    #[test]
    fn named_types_and_vectors_follow_the_crate() {
        let krate = Crate {
            defaults: ["Thing".to_string()].into_iter().collect(),
            ..Crate::default()
        };
        assert_eq!(
            values("Thing", None, &krate),
            strings(&["Default::default()"])
        );
        assert_eq!(
            values("crate::a::Thing", None, &krate),
            strings(&["Default::default()"])
        );
        assert_eq!(
            values("Self", Some("Thing"), &krate),
            strings(&["Default::default()"])
        );
        assert_eq!(values("Self", Some("Other"), &krate), Vec::<String>::new());
        assert_eq!(
            values("Option<Self>", Some("Thing"), &krate),
            strings(&["None", "Some(Default::default())"])
        );
        let alloc = Crate {
            no_std: true,
            alloc: true,
            ..Crate::default()
        };
        // The prelude of a `no_std` crate is `core`'s: what `alloc` gives
        // is named by its path.
        let cases: &[(&str, &[&str])] = &[
            ("Vec<u8>", &["alloc::vec::Vec::new()", "alloc::vec![0]"]),
            (
                "String",
                &["alloc::string::String::new()", "\"xyzzy\".into()"],
            ),
            (
                "Box<u8>",
                &["alloc::boxed::Box::new(0)", "alloc::boxed::Box::new(1)"],
            ),
            (
                "Rc<bool>",
                &["alloc::rc::Rc::new(true)", "alloc::rc::Rc::new(false)"],
            ),
            (
                "Arc<u8>",
                &["alloc::sync::Arc::new(0)", "alloc::sync::Arc::new(1)"],
            ),
            (
                "Option<Vec<u8>>",
                &[
                    "None",
                    "Some(alloc::vec::Vec::new())",
                    "Some(alloc::vec![0])",
                ],
            ),
        ];
        for (ty, expected) in cases {
            assert_eq!(values(ty, None, &alloc), strings(expected), "{ty}");
        }
        let bare = Crate {
            no_std: true,
            ..Crate::default()
        };
        for ty in [
            "Vec<u8>", "String", "Box<u8>", "Rc<u8>", "Arc<u8>", "ExitCode",
        ] {
            assert_eq!(values(ty, None, &bare), Vec::<String>::new(), "{ty}");
        }
        assert_eq!(values("Option<String>", None, &bare), strings(&["None"]));
    }

    // spec: none - phase plan E0, 6.10, "Values of `value`": the aliases of
    // a file are its `type` items with a body outside traits and impls,
    // wherever the file starts; the parameters are the names that open each
    // `,`-separated part of the generics at depth one, `>>` closing two
    // levels; the body ends at the `;` outside brackets.
    #[test]
    fn aliases_are_read_outside_traits_with_their_parameters_and_body() {
        let alias = |name: &str, params: &[&str], body: &str| Alias {
            name: name.to_string(),
            params: strings(params),
            body: body.to_string(),
        };
        let cases: &[(&str, Vec<Alias>)] = &[
            ("trait T { type A = u8; }", vec![]),
            ("trait T;\ntype A = u8;", vec![alias("A", &[], "u8")]),
            ("type A = u8;", vec![alias("A", &[], "u8")]),
            ("type A<T", vec![]),
            (
                "type A<T: Into<Vec<u8>>, U> = (T, U);",
                vec![alias("A", &["T", "U"], "(T, U)")],
            ),
            (
                "type A<T: Into<u8>, U> = T;",
                vec![alias("A", &["T", "U"], "T")],
            ),
            ("type A<F: Fn(u8, u16)> = F;", vec![alias("A", &["F"], "F")]),
            // A `,` inside brackets opens no parameter.
            (
                "type A<F: Fn(u8, u16) + Copy> = F;",
                vec![alias("A", &["F"], "F")],
            ),
            (
                "type A<'a, const N: usize> = [&'a u8; N];",
                vec![alias("A", &["N"], "[&'a u8; N]")],
            ),
            (
                "type A = [Vec<Vec<u8>>; 2];",
                vec![alias("A", &[], "[Vec<Vec<u8>>; 2]")],
            ),
            (
                "type A = [Vec<u8>; 2];",
                vec![alias("A", &[], "[Vec<u8>; 2]")],
            ),
            ("type A;", vec![]),
            ("type A = ;", vec![]),
        ];
        for (text, expected) in cases {
            assert_eq!(&aliases(text), expected, "{text}");
        }
    }

    // spec: none - phase plan E0, 6.10, "Values of `value`": a type alias
    // declared in the crate has the values of the type it names, its
    // parameters replaced by the arguments written; the builtin names come
    // first, so `type Result<T> = core::result::Result<T, E>` keeps `Ok`;
    // an alias that names itself, directly or through others, has none; a
    // `const` parameter keeps its place among the parameters, and an array
    // whose length names one has no values.
    #[test]
    fn an_alias_has_the_values_of_its_type() {
        let text = "pub type FixedMap<K, V> = HashMap<K, V, BuildHasherDefault<H>>;\n\
                    type Pair<T> = (T, bool);\n\
                    type Count = u8;\n\
                    pub(crate) type Result<T> = core::result::Result<T, Error>;\n\
                    type Loop = Other;\ntype Other = Loop;\n\
                    trait Tr { type Item; type Out = u8; }\n\
                    type Twice = u8;\nmod m { type Twice = bool; }\n\
                    type Two = [u8; 2];\n\
                    type Arr<T, const N: usize> = [T; N];\n\
                    type Brr<const N: usize, T> = Option<T>;\n\
                    type Sq<T> = [T; 2];\n\
                    type Dbl<T, const N: usize> = [T; N * 2];";
        let krate = Crate {
            aliases: aliases(text),
            ..Crate::default()
        };
        let cases: &[(&str, &[&str])] = &[
            ("FixedMap<u64, Vec<u32>>", &["Default::default()"]),
            ("Pair<u8>", &["(0, true)"]),
            ("Count", &["0", "1"]),
            ("Option<Count>", &["None", "Some(0)", "Some(1)"]),
            ("Result<bool>", &["Ok(true)", "Ok(false)"]),
            ("Loop", &[]),
            ("Twice", &[]),
            ("Item", &[]),
            ("Two", &["[0; 2]", "[1; 2]"]),
            // A length that names a parameter is not written at the call.
            ("Arr<u8, 4>", &[]),
            ("Brr<4, u8>", &["None", "Some(0)", "Some(1)"]),
            ("Sq<u8>", &["[0; 2]", "[1; 2]"]),
            ("Dbl<u8, 3>", &[]),
        ];
        for (ty, expected) in cases {
            assert_eq!(values(ty, None, &krate), strings(expected), "{ty}");
        }
    }

    // spec: none - phase plan E0, 6.10, "Values of `value`": an alias is
    // followed `ALIAS_DEPTH` (8) aliases deep, and a chain one longer ends
    // with no values, as one that names itself does; a type followed by
    // more words is not read and has none.
    #[test]
    fn an_alias_is_followed_eight_deep_and_a_type_ends_its_text() {
        let chain = |length: usize| {
            let text: String = (0..length)
                .map(|n| {
                    let next = if n + 1 == length {
                        "u8".to_string()
                    } else {
                        format!("A{}", n + 1)
                    };
                    format!("type A{n} = {next};\n")
                })
                .collect();
            Crate {
                aliases: aliases(&text),
                ..Crate::default()
            }
        };
        assert_eq!(values("A0", None, &chain(8)), strings(&["0", "1"]));
        assert_eq!(values("A0", None, &chain(9)), Vec::<String>::new());
        assert_eq!(
            values("bool )", None, &Crate::default()),
            Vec::<String>::new()
        );
    }

    // spec: none - phase plan E0, 6.10, "Constants": a read written
    // `self::NAME` names the item of its own module, and the path stays
    // before the sibling's name.
    #[test]
    fn a_read_through_self_names_the_item_of_its_module() {
        assert_eq!(
            copy("const N: u32 = 7;\nfn g() -> Q { Q(self::N) }"),
            format!(
                "const N: u32 = 7; {ALLOW} const __m0_N: u32 = 8; {ALLOW} const __m1_N: u32 = 6; \
                 {ALLOW} const __m2_N: u32 = 0;\nfn g() -> Q {{ Q((if __m(0) {{ self::__m0_N }} \
                 else if __m(1) {{ self::__m1_N }} else if __m(2) {{ self::__m2_N }} \
                 else {{ self::N }})) }}"
            )
        );
    }

    // spec: none - phase plan E0, 6.10, as built in A19a sub-step 3c, (2):
    // a read through `Self` names an associated item, never one of another
    // file, so it gets no form; neither do the `use` declarations of a glob
    // or of a `::`-rooted path.
    #[test]
    fn self_paths_globs_and_rooted_uses_get_no_form() {
        let text = "use ::core::X;\nuse crate::g::*;\nuse crate::h::Y;\n\
                    impl S { fn f() -> Q { Q(Self::Z) } }";
        let analysis = analysed(text);
        let mut found = forms(analysis.outward());
        found.retain(|form| !form.ends_with("::Q"));
        assert_eq!(found, Vec::<String>::new());
        assert_eq!(forms(analysis.imports()), ["crate::h::Y"]);
    }

    // spec: none - phase plan E0, 6.10, genre `constant`: the uses of an
    // item are counted as the identifier tokens of its name; comments,
    // strings and longer names do not count.
    #[test]
    fn the_names_of_items_are_counted_as_tokens() {
        let names: BTreeSet<String> = ["N".to_string(), "M".to_string()].into();
        assert_eq!(
            count(
                "fn f() -> u8 { N + N_2 + N } // N\nconst S: &str = \"N\";",
                &names
            ),
            [("N".to_string(), 2)].into()
        );
        // The analysis of a file counts over the tokens it has read.
        let text = "fn f() -> u8 { N + M } // M\nconst S: &str = \"N\";";
        let analysis = analyse(text, &Crate::default(), &Exclusions::default()).unwrap();
        assert_eq!(
            analysis.count(&names),
            [("M".to_string(), 1), ("N".to_string(), 1)].into()
        );
    }

    // spec: none - phase plan E0, 6.10: `MU001` names the mutant as
    // `<file>:<line>:<column>: <genre>: <what>`, and the report counts per
    // genre, by the names of the genres the plan lists.
    #[test]
    fn each_genre_has_the_name_of_the_plan() {
        let names: Vec<&str> = [
            Genre::Binary,
            Genre::Assign,
            Genre::Unary,
            Genre::Literal,
            Genre::Constant,
            Genre::Value,
            Genre::Delete,
            Genre::Arm,
            Genre::Guard,
        ]
        .into_iter()
        .map(Genre::name)
        .collect();
        assert_eq!(
            names,
            [
                "binary", "assign", "unary", "literal", "constant", "value", "delete", "arm",
                "guard"
            ]
        );
    }

    // spec: none - phase plan E0, 6.10: "decided from the tokens": a
    // `#[derive(..)]` that names `Default`, or `impl Default for T` and
    // `impl<..> Default for T<..>`.
    #[test]
    fn defaults_are_read_from_derives_and_impls() {
        let text = "#[derive(Debug, Default, Clone)]\npub struct A { x: u8 }\n\
                    #[derive(Clone)]\nstruct B;\n\
                    #[derive(Default)]\n#[allow(x)]\nenum C { #[default] X }\n\
                    impl Default for D { fn default() -> Self { D } }\n\
                    impl<T> std::default::Default for E<T> { fn default() -> Self { E } }";
        assert_eq!(defaults(text), strings(&["A", "C", "D", "E"]));
    }

    // spec: none - phase plan E0, 6.10, row `value`: "declared in the same
    // crate with `Default` in its `#[derive(..)]` or with an `impl Default
    // for` it (decided from the tokens)": a restricted visibility belongs
    // to the item, and the names come in the order of the text; a derive
    // under `cfg_attr` is not one of `#[derive(..)]`.
    #[test]
    fn defaults_take_restricted_visibility_and_keep_the_order_of_the_text() {
        let text = "impl Default for D { fn default() -> Self { D } }\n\
                    #[derive(Default)]\npub(crate) struct F;\n\
                    #[derive(Default)]\npub(in crate::a) enum G { #[default] X }\n\
                    #[cfg_attr(x, derive(Default))]\nstruct H;";
        assert_eq!(defaults(text), strings(&["D", "F", "G"]));
    }

    // spec: none - phase plan E0, 6.10, row `value`: "with an `impl Default
    // for` it (decided from the tokens)": the type is the last name outside
    // generics before the body or `where`; `<<`, `>>`, groups and a
    // `for<'a>` inside the generics do not end them.
    #[test]
    fn an_impl_names_its_type_outside_generics_and_where() {
        for (text, expected) in [
            ("impl<T> Default for W<<T as Tr>::Out> {}", &["W"][..]),
            ("impl Default for W<Vec<u8>> {}", &["W"]),
            ("impl Default for (u8, W) {}", &[]),
            ("impl Default for H<dyn for<'a> Fn(&'a u8)> {}", &["H"]),
            ("impl<T> Default for W<T> where T: Copy {}", &["W"]),
        ] {
            assert_eq!(defaults(text), strings(expected), "{text}");
        }
    }

    // spec: none - Rust Reference, `[items.impl.trait]`: "impl Trait for
    // Type"; the trait is the last name before the `for` outside generics,
    // and a `for<'a>` inside the trait's generics is not that `for`.
    #[test]
    fn the_trait_of_an_impl_is_named_before_the_for_outside_generics() {
        let text = "impl Tr<dyn for<'a> Fn(&'a u8)> for W {}";
        let found: Vec<(Option<String>, Option<String>)> = impls(text, &code(text))
            .into_iter()
            .map(|block| (block.implements, block.self_ty))
            .collect();
        assert_eq!(found, [(Some("Tr".to_string()), Some("W".to_string()))]);
    }

    // spec: none - phase plan E0, 6.10, row `value`: "`Self` or a named
    // type", decided by the `impl` block the method stands in, whose body
    // is the brace after the generics, not one inside them.
    #[test]
    fn the_body_of_an_impl_is_not_a_brace_in_its_generics() {
        let krate = Crate {
            defaults: ["S".to_string()].into_iter().collect(),
            ..Crate::default()
        };
        let found = rewrite(
            "impl Tr for S<{ N }> { fn new() -> Self { make() } }",
            &krate,
            &Exclusions::default(),
        )
        .unwrap();
        let values: Vec<&str> = found
            .mutants
            .iter()
            .filter(|mutant| mutant.genre == Genre::Value)
            .map(|mutant| mutant.what.as_str())
            .collect();
        assert_eq!(values, vec!["replace new -> Self with Default::default()"]);
    }

    // spec: none - phase plan E0, 6.10, row `value`: "`Self` or a named
    // type", decided by the `impl` block the method stands in; `async fn`
    // gets no value, its body is still mutated.
    #[test]
    fn self_is_the_type_of_the_impl_block() {
        let krate = Crate {
            defaults: ["S".to_string()].into_iter().collect(),
            ..Crate::default()
        };
        let found = rewrite(
            "impl<T> Tr for S<T> { fn new() -> Self { make() } }\n\
             async fn g() -> u8 { h(); 1 }",
            &krate,
            &Exclusions::default(),
        )
        .unwrap();
        let whats: Vec<&str> = found.mutants.iter().map(|m| m.what.as_str()).collect();
        assert_eq!(
            whats,
            vec![
                "replace new -> Self with Default::default()",
                "delete statement in g",
                "replace 1 with 2 in g",
                "replace 1 with 0 in g",
            ]
        );
    }

    const ALLOW: &str = "#[allow(dead_code, non_upper_case_globals)]";

    /// The mutants of `text` of the genre `constant`: what, and mixed.
    fn constants(text: &str) -> Vec<(String, bool)> {
        rewrite(text, &Crate::default(), &Exclusions::default())
            .unwrap()
            .mutants
            .into_iter()
            .filter(|mutant| mutant.genre == Genre::Constant)
            .map(|mutant| (mutant.what, mutant.mixed))
            .collect()
    }

    // spec: none - phase plan E0, 6.10, "Constants": an item that holds one integer literal gets the three variants of `literal`, each a sibling `__m<i>_NAME` next to the original; every runtime use becomes `(if on(i) { __m<i>_NAME } else { NAME })`.
    #[test]
    fn a_constant_with_one_literal_gets_three_siblings() {
        let text = "const LIMIT: usize = 64;\nfn f() -> N { N(LIMIT) }";
        assert_eq!(
            copy(text),
            format!(
                "const LIMIT: usize = 64; {ALLOW} const __m0_LIMIT: usize = 65; \
                 {ALLOW} const __m1_LIMIT: usize = 63; {ALLOW} const __m2_LIMIT: usize = 0;\n\
                 fn f() -> N {{ N((if __m(0) {{ __m0_LIMIT }} else if __m(1) {{ __m1_LIMIT }} \
                 else if __m(2) {{ __m2_LIMIT }} else {{ LIMIT }})) }}"
            )
        );
        assert_eq!(
            constants(text),
            vec![
                ("replace 64 with 65 in LIMIT".to_string(), false),
                ("replace 64 with 63 in LIMIT".to_string(), false),
                ("replace 64 with 0 in LIMIT".to_string(), false),
            ]
        );
    }

    // spec: none - phase plan E0, 6.10, "Constants": the numbers are local to the file in source order, so a use before the item already names the item's numbers; the values stay inside the written type (`255` of a `u8` has no `256`).
    #[test]
    fn a_use_before_the_item_names_its_numbers() {
        assert_eq!(
            copy("fn f() -> N { N(5, MAX) }\nconst MAX: u8 = 255;"),
            format!(
                "fn f() -> N {{ N((if __m(0) {{ 6 }} else if __m(1) {{ 4 }} else if __m(2) {{ 0 }} \
                 else {{ 5 }}), (if __m(3) {{ __m3_MAX }} else if __m(4) {{ __m4_MAX }} else {{ MAX }})) }}\n\
                 const MAX: u8 = 255; {ALLOW} const __m3_MAX: u8 = 254; {ALLOW} const __m4_MAX: u8 = 0;"
            )
        );
    }

    // spec: none - phase plan E0, 6.10, "Constants": a table of two to eight literals gets `n ^ 1` in one entry, one mutant per entry; an indexed use of an array becomes `(if on(i) { &__m<i>_NAME } else { &NAME })[k]`, and a use without an index takes no `&`; the literal of the array type is not an entry.
    #[test]
    fn a_table_of_three_gets_one_mutant_per_entry() {
        let text = "const T: [u8; 3] = [1, 2, 3];\nfn f(i: usize) -> N { N(T[i]) }";
        assert_eq!(
            copy(text),
            format!(
                "const T: [u8; 3] = [1, 2, 3]; {ALLOW} const __m0_T: [u8; 3] = [0, 2, 3]; \
                 {ALLOW} const __m1_T: [u8; 3] = [1, 3, 3]; {ALLOW} const __m2_T: [u8; 3] = [1, 2, 2];\n\
                 fn f(i: usize) -> N {{ N((if __m(0) {{ &__m0_T }} else if __m(1) {{ &__m1_T }} \
                 else if __m(2) {{ &__m2_T }} else {{ &T }})[i]) }}"
            )
        );
        assert_eq!(
            constants(text),
            vec![
                ("replace 1 with 0 in T".to_string(), false),
                ("replace 2 with 3 in T".to_string(), false),
                ("replace 3 with 2 in T".to_string(), false),
            ]
        );
        assert_eq!(
            copy("const T: [u8; 3] = [1, 2, 3];\nfn f() -> N { N(T) }"),
            format!(
                "const T: [u8; 3] = [1, 2, 3]; {ALLOW} const __m0_T: [u8; 3] = [0, 2, 3]; \
                 {ALLOW} const __m1_T: [u8; 3] = [1, 3, 3]; {ALLOW} const __m2_T: [u8; 3] = [1, 2, 2];\n\
                 fn f() -> N {{ N((if __m(0) {{ __m0_T }} else if __m(1) {{ __m1_T }} \
                 else if __m(2) {{ __m2_T }} else {{ T }})) }}"
            )
        );
    }

    // spec: none - phase plan E0, 6.10, "Constants": a larger table gets `n ^ 1` in every entry at once, one mutant for the table; a use under `&` keeps the borrow in each branch, so promotion to `'static` is kept.
    #[test]
    fn a_table_of_nine_gets_one_mutant() {
        let text = "static T: [u16; 9] = [1, 2, 3, 4, 5, 6, 7, 8, 9];\nfn f() -> N { N(&T) }";
        assert_eq!(
            copy(text),
            format!(
                "static T: [u16; 9] = [1, 2, 3, 4, 5, 6, 7, 8, 9]; \
                 {ALLOW} static __m0_T: [u16; 9] = [0, 3, 2, 5, 4, 7, 6, 9, 8];\n\
                 fn f() -> N {{ N((if __m(0) {{ &__m0_T }} else {{ &T }})) }}"
            )
        );
        assert_eq!(
            constants(text),
            vec![("replace each entry n with n ^ 1 in T".to_string(), false)]
        );
    }

    // spec: none - phase plan E0, 6.10, "Constants": the path is written as at the use, `Self::NAME` inside the same `impl`; the sibling stands in the `impl` too.
    #[test]
    fn a_use_by_self_names_the_sibling_by_self() {
        assert_eq!(
            copy("impl S {\n    const N: u32 = 7;\n    fn f() -> Q { Q(Self::N) }\n}"),
            format!(
                "impl S {{\n    const N: u32 = 7; {ALLOW} const __m0_N: u32 = 8; \
                 {ALLOW} const __m1_N: u32 = 6; {ALLOW} const __m2_N: u32 = 0;\n    \
                 fn f() -> Q {{ Q((if __m(0) {{ Self::__m0_N }} else if __m(1) {{ Self::__m1_N }} \
                 else if __m(2) {{ Self::__m2_N }} else {{ Self::N }})) }}\n}}"
            )
        );
    }

    // spec: none - phase plan E0, 6.10, "Constants": a path whose module part names the item's module, `super::NAME`, is rewritten; the inline module gets the switch.
    #[test]
    fn a_use_by_super_is_rewritten() {
        assert_eq!(
            copy("const N: i32 = -2;\nmod inner {\n    fn f() -> Q { Q(super::N) }\n}"),
            format!(
                "const N: i32 = -2; {ALLOW} const __m0_N: i32 = -1; \
                 {ALLOW} const __m1_N: i32 = -3; {ALLOW} const __m2_N: i32 = 0;\n\
                 mod inner {{ use super::__m;\n    fn f() -> Q {{ Q((if __m(0) {{ super::__m0_N }} \
                 else if __m(1) {{ super::__m1_N }} else if __m(2) {{ super::__m2_N }} \
                 else {{ super::N }})) }}\n}}"
            )
        );
    }

    // spec: none - phase plan E0, 6.10, "Constants": a use through a `use` import elsewhere is not rewritten, and the item's mutants are counted as `mixed`.
    #[test]
    fn a_use_through_an_import_elsewhere_is_not_rewritten() {
        let text = "mod a {\n    pub const N: u8 = 1;\n    fn g() -> Q { Q(N) }\n}\n\
                    mod b {\n    use super::a::N;\n    fn f() -> Q { Q(N) }\n}";
        let copied = copy(text);
        assert!(
            copied.ends_with("mod b {\n    use super::a::N;\n    fn f() -> Q { Q(N) }\n}"),
            "{copied}"
        );
        assert!(
            copied.contains(
                "fn g() -> Q { Q((if __m(0) { __m0_N } else if __m(1) { __m1_N } else { N })) }"
            ),
            "{copied}"
        );
        assert_eq!(
            constants(text),
            vec![
                ("replace 1 with 2 in N".to_string(), true),
                ("replace 1 with 0 in N".to_string(), true),
            ]
        );
    }

    // spec: none - phase plan E0, 6.10, "Constants": a use in a const context (an array length, a pattern, another item) is not rewritten and makes the item `mixed`.
    #[test]
    fn a_use_in_an_array_length_is_not_rewritten() {
        let text = "const N: usize = 4;\nfn f(x: u8) -> Q { Q([x; N], N) }";
        assert_eq!(
            copy(text),
            format!(
                "const N: usize = 4; {ALLOW} const __m0_N: usize = 5; \
                 {ALLOW} const __m1_N: usize = 3; {ALLOW} const __m2_N: usize = 0;\n\
                 fn f(x: u8) -> Q {{ Q([x; N], (if __m(0) {{ __m0_N }} else if __m(1) {{ __m1_N }} \
                 else if __m(2) {{ __m2_N }} else {{ N }})) }}"
            )
        );
        assert!(constants(text).iter().all(|(_, mixed)| *mixed));
    }

    // spec: none - phase plan E0, 6.10, "Constants": not in a function that declares a local item of the same name; a binding cannot have the name (a pattern names the constant, and a `let` cannot shadow a static, E0530).
    #[test]
    fn a_use_shadowed_by_a_local_item_is_not_rewritten() {
        let text =
            "const N: u32 = 7;\nfn f() -> Q { const N: u32 = 1; Q(N) }\nfn g() -> Q { Q(N) }";
        let copied = copy(text);
        assert!(
            copied.contains("\nfn f() -> Q { const N: u32 = 1; Q(N) }\n"),
            "{copied}"
        );
        assert!(
            copied.ends_with(
                "fn g() -> Q { Q((if __m(0) { __m0_N } else if __m(1) { __m1_N } \
                 else if __m(2) { __m2_N } else { N })) }"
            ),
            "{copied}"
        );
    }

    // spec: none - phase plan E0, 6.10, "Constants", as built in A19a
    // sub-step 3c, (4): a sibling takes its item's visibility, however many
    // tokens the `pub(…)` holds; the own text and the site of its mutant
    // are the sibling itself, without the space before it.
    #[test]
    fn a_sibling_is_its_mutants_text_and_site() {
        let found = rewrite(
            "pub(in crate) const C: u8 = 5;\nfn f() -> N { N(C) }",
            &Crate::default(),
            &Exclusions::default(),
        )
        .unwrap();
        let sibling = format!("{ALLOW} pub(in crate) const __m0_C: u8 = 6;");
        let first = found.mutants.first().unwrap();
        assert_eq!(first.what, "replace 5 with 6 in C");
        assert_eq!(
            first.text.and_then(|text| text.text(&found.text)),
            Some(sibling.as_str())
        );
        assert_eq!(first.site.text(&found.text), Some(sibling.as_str()));
    }

    // spec: none - phase plan E0, 6.10, "Constants": only items whose written type is an integer type, or an array or a reference to a slice of one, are mutated; not atomics, not `static mut`, not trait associated constants, not items used only in const contexts, not test code; a `cfg` attribute of the item is kept on its siblings; as built in A19a sub-step 3c, (4), so is its visibility, so that reads in other files reach them.
    #[test]
    fn only_integer_items_with_runtime_uses_are_mutated() {
        for text in [
            "static C: AtomicU32 = AtomicU32::new(0);\nfn f() -> Q { Q(C.load()) }",
            "static mut X: u32 = 1;\nfn f() -> Q { Q(X) }",
            "trait T { const N: u32 = 1; fn f() -> Q { Q(Self::N) } }",
            "impl T for S { const N: u32 = 2; fn f() -> Q { Q(Self::N) } }",
            "const N: usize = 2;\nconst M: usize = N * 2;\nfn f(x: [u8; N]) -> Q { Q(x) }",
            "#[cfg(test)]\nmod tests {\n    const N: u8 = 3;\n    fn f() -> Q { Q(N) }\n}",
            "const F: f32 = 1.0;\nfn f() -> Q { Q(F) }",
        ] {
            assert_eq!(copy(text), text);
        }
        let text = "#[cfg(unix)]\n/// Doc.\npub const S: &[u8] = &[2, 3];\nfn f(i: usize) -> Q { Q(S[i]) }";
        assert_eq!(
            copy(text),
            format!(
                "#[cfg(unix)]\n/// Doc.\npub const S: &[u8] = &[2, 3]; \
                 {ALLOW} #[cfg(unix)] pub const __m0_S: &[u8] = &[3, 3]; \
                 {ALLOW} #[cfg(unix)] pub const __m1_S: &[u8] = &[2, 2];\n\
                 fn f(i: usize) -> Q {{ Q((if __m(0) {{ __m0_S }} else if __m(1) {{ __m1_S }} \
                 else {{ S }})[i]) }}"
            )
        );
    }

    // spec: none - phase plan E0, 6.10, "Constants": the sibling is written on the line of the item's `;`, so the lines of the copy after it stay those of the original; comments are left out; `n ^ 1` stays inside the item's type (`-128 ^ 1` has no `i8`).
    #[test]
    fn a_sibling_of_a_table_on_several_lines_is_one_line() {
        let text = "const T: [i8; 2] = [\n    -128, // lowest\n    5,\n];\nfn f(i: usize) -> Q { Q(T[i]) }";
        assert_eq!(
            copy(text),
            format!(
                "const T: [i8; 2] = [\n    -128, // lowest\n    5,\n]; \
                 {ALLOW} const __m0_T: [i8; 2] = [ -128, 4, ];\n\
                 fn f(i: usize) -> Q {{ Q((if __m(0) {{ &__m0_T }} else {{ &T }})[i]) }}"
            )
        );
        assert_eq!(
            constants(text),
            vec![("replace 5 with 4 in T".to_string(), false)]
        );
    }

    /// The paths of `list` as `crate::a::N` or `up<k>::a::N`, with the
    /// name as written after it when that differs.
    fn forms(list: &[Outward]) -> Vec<String> {
        list.iter()
            .map(|form| {
                let base = match form.base {
                    Base::Crate => "crate".to_string(),
                    Base::Up(steps) => format!("up{steps}"),
                };
                let path = format!("{base}::{}", form.segments.join("::"));
                if form.segments.last() == Some(&form.last) {
                    path
                } else {
                    format!("{path} ({})", form.last)
                }
            })
            .collect()
    }

    fn analysed(text: &str) -> Analysis<'_> {
        analyse(text, &Crate::default(), &Exclusions::default()).unwrap()
    }

    // spec: none - Rust Reference, `[paths.qualifiers]` (`crate`, `self`,
    // `super`) and `[items.use]`; phase plan E0, 6.10, as built in A19a
    // sub-step 3c, (2): a read the file alone cannot resolve is put into a
    // form relative to the file: `super` past the top of the file counts
    // steps up from its module; a first segment that a `use` of the read's
    // own module brings in is replaced by that path; any other path goes
    // into a child module; a single name no `use` brings in, a read shadowed
    // by a local `use`, test code and code under a false `cfg` give none.
    #[test]
    fn a_read_the_file_cannot_resolve_is_put_into_a_form() {
        let text = "use crate::m::A;\nuse super::up::B as Bee;\nuse crate::deep;\n\
                    mod i {\n    use super::super::C;\n    \
                    fn f() -> Q { Q(C, super::D, super::super::super::E, self::j::F, crate::G, j::H, Z) }\n    \
                    mod j {}\n}\n\
                    fn g() -> Q { Q(A, Bee, deep::K, other::L) }\n\
                    fn h() -> Q { use crate::m::A; Q(A) }\n\
                    #[cfg(test)]\nmod tests {\n    use crate::m::T;\n    fn t() -> Q { Q(T, crate::U) }\n}\n\
                    #[cfg(windows)]\nfn w() -> Q { Q(crate::W) }\n";
        let analysis = analysed(text);
        let mut found = forms(analysis.outward());
        found.retain(|form| !form.ends_with("::Q"));
        assert_eq!(
            found,
            [
                "up1::C",
                "up0::D",
                "up2::E",
                "up0::i::j::F",
                "crate::G",
                "up0::i::j::H",
                "crate::m::A",
                "up1::up::B (Bee)",
                "crate::deep::K",
                "up0::other::L",
            ]
        );
        assert_eq!(
            forms(analysis.imports()),
            ["crate::m::A", "up1::up::B", "crate::deep", "up1::C"]
        );
    }

    // spec: none - phase plan E0, 6.10: no read "in a function, or a
    // function around it, that declares a local item of the name the path
    // begins or ends with"; either name is enough.
    #[test]
    fn a_read_whose_first_or_last_name_is_local_gets_no_form() {
        let text = "fn f() -> Q { const L: u8 = 1; Q(other::L, other::M) }\n\
                    fn g() -> Q { const other: u8 = 1; Q(other::K) }";
        let mut found = forms(analysed(text).outward());
        found.retain(|form| !form.ends_with("::Q"));
        assert_eq!(found, ["up0::other::M"]);
    }

    // spec: none - phase plan E0, 6.10, as built in A19a sub-step 3c, (4):
    // a read resolved into another file is written with the `__m` of that
    // file and the sibling in the item's module, both by absolute path, and
    // takes no `use super::__m`; one into its own file is an ordinary read
    // with the path written before the sibling's name; a target without
    // numbers and an unresolved read stay as they are; siblings take their
    // item's visibility.
    #[test]
    fn a_read_into_another_file_names_that_file() {
        let text = "pub(crate) const M: u8 = 3;\n\
                    fn f(i: usize) -> Q { Q(crate::a::N, X[i], crate::c::Y, other::Z) }\n\
                    mod i { fn g() -> Q { Q(crate::M) } }\nuse crate::b::X;";
        let analysis = analysed(text);
        let at = |path: &str| {
            forms(analysis.outward())
                .iter()
                .position(|form| form == path)
                .unwrap()
        };
        let target = |switch: &str, module: &str, name: &str, array: bool, ids: &[u32]| {
            Link::Other(Target {
                switch: switch.to_string(),
                module: module.to_string(),
                name: name.to_string(),
                array,
                ids: ids.to_vec(),
            })
        };
        let links = Links {
            reads: [
                (
                    at("crate::a::N"),
                    target("crate::a::", "crate::a::", "N", false, &[4, 5]),
                ),
                (
                    at("crate::b::X"),
                    target("crate::b::", "crate::b::inner::", "X", true, &[7]),
                ),
                (
                    at("crate::c::Y"),
                    target("crate::c::", "crate::c::", "Y", false, &[]),
                ),
                (
                    at("crate::M"),
                    Link::Own {
                        item: 0,
                        prefix: "crate::".to_string(),
                    },
                ),
            ]
            .into(),
            ..Links::default()
        };
        let copy = analysis.write(&BTreeSet::new(), &links);
        assert_eq!(
            copy.text,
            format!(
                "pub(crate) const M: u8 = 3; {ALLOW} pub(crate) const __m0_M: u8 = 4; \
                 {ALLOW} pub(crate) const __m1_M: u8 = 2; {ALLOW} pub(crate) const __m2_M: u8 = 0;\n\
                 fn f(i: usize) -> Q {{ Q((if crate::a::__m(4) {{ crate::a::__m4_N }} \
                 else if crate::a::__m(5) {{ crate::a::__m5_N }} else {{ crate::a::N }}), \
                 (if crate::b::__m(7) {{ &crate::b::inner::__m7_X }} else {{ &X }})[i], \
                 crate::c::Y, other::Z) }}\n\
                 mod i {{ use super::__m; fn g() -> Q {{ Q((if __m(0) {{ crate::__m0_M }} \
                 else if __m(1) {{ crate::__m1_M }} else if __m(2) {{ crate::__m2_M }} \
                 else {{ crate::M }})) }} }}\nuse crate::b::X;"
            )
        );
        assert_eq!(copy.count, 3);
        assert_eq!(copy.ids, [vec![0, 1, 2]]);
        // A file with reads into other files only has no switch of its own.
        let text = "mod i { fn g() -> Q { Q(crate::a::N) } }";
        let analysis = analysed(text);
        let links = Links {
            reads: [(0, target("crate::a::", "crate::a::", "N", false, &[1]))].into(),
            ..Links::default()
        };
        let copy = analysis.write(&BTreeSet::new(), &links);
        assert_eq!(
            copy.text,
            "mod i { fn g() -> Q { Q((if crate::a::__m(1) { crate::a::__m1_N } \
             else { crate::a::N })) } }"
        );
        assert_eq!(copy.count, 0);
        // A read of an array without an index takes no `&`.
        let links = Links {
            reads: [(0, target("crate::a::", "crate::a::", "N", true, &[1]))].into(),
            ..Links::default()
        };
        assert_eq!(
            analysis.write(&BTreeSet::new(), &links).text,
            "mod i { fn g() -> Q { Q((if crate::a::__m(1) { crate::a::__m1_N } \
             else { crate::a::N })) } }"
        );
        // The reads of code under a false `cfg` are dropped and those left
        // numbered again, so a link names the read by its place among them.
        let text = "#[cfg(windows)]\nfn w() -> Q { Q(crate::a::V) }\n\
                    mod i { fn g() -> Q { Q(crate::a::N) } }";
        let analysis = analysed(text);
        let links = Links {
            reads: [(0, target("crate::a::", "crate::a::", "N", false, &[1]))].into(),
            ..Links::default()
        };
        assert_eq!(
            analysis.write(&BTreeSet::new(), &links).text,
            "#[cfg(windows)]\nfn w() -> Q { Q(crate::a::V) }\n\
             mod i { fn g() -> Q { Q((if crate::a::__m(1) { crate::a::__m1_N } \
             else { crate::a::N })) } }"
        );
    }

    // spec: none - phase plan E0, 6.10, as built in A19a sub-step 3c, (5):
    // an item read only in other files gets its mutants, and is `mixed` when
    // the crate says another file uses it in a way that keeps the value.
    #[test]
    fn an_item_read_only_elsewhere_gets_mutants() {
        let text = "pub const N: u8 = 1;\n";
        let analysis = analysed(text);
        assert_eq!(
            analysis.exports(),
            [Export {
                item: 0,
                name: "N".to_string(),
                module: Vec::new(),
                array: false,
            }]
        );
        let plain = analysis.write(&BTreeSet::new(), &Links::default());
        assert_eq!(plain.text, text);
        let links = Links {
            elsewhere: [(0, 2)].into(),
            ..Links::default()
        };
        let copy = analysis.write(&BTreeSet::new(), &links);
        assert_eq!(
            copy.text,
            format!(
                "pub const N: u8 = 1; {ALLOW} pub const __m0_N: u8 = 2; \
                 {ALLOW} pub const __m1_N: u8 = 0;\n"
            )
        );
        assert!(copy.mutants.iter().all(|mutant| !mutant.mixed));
        let links = Links {
            elsewhere: [(0, 1)].into(),
            mixed: [0].into(),
            ..Links::default()
        };
        let copy = analysis.write(&[1].into(), &links);
        assert_eq!(copy.ids, [vec![0]]);
        assert!(copy.mutants.iter().all(|mutant| mutant.mixed));
        // An item in an inline module exports its module path; one in an
        // `impl` none.
        let analysis =
            analysed("mod a { mod b { const T: [u8; 2] = [1, 2]; } }\nimpl S { const K: u8 = 1; }");
        assert_eq!(
            analysis.exports(),
            [Export {
                item: 0,
                name: "T".to_string(),
                module: vec!["a".to_string(), "b".to_string()],
                array: true,
            }]
        );
    }
}
