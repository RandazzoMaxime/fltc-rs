//! Names of types, and `new` without `Default`.

use ftl_syntax::Kind as K;
use ftl_syntax::parse::qual;
use ftl_types::ty::Kind;

use super::bcommon::tokens;
use crate::exports::Exports;
use crate::{Cx, Fact, Group, Lint, Pass, Rule, around, lint};

static ACRONYMS: Lint = lint("clippy::upper_case_acronyms", Group::Style);
static NEW_WITHOUT_DEFAULT: Lint = lint("clippy::new_without_default", Group::Style);

pub static RULES: &[Rule] = &[
    Rule { lints: &[], pass: Pass::Item(candidates) },
    Rule { lints: &[&ACRONYMS, &NEW_WITHOUT_DEFAULT], pass: Pass::Finish(finish) },
];

/// Leaves what `finish` decides: names that may be too loud, `new`s, and the types that have a `Default`.
fn candidates(cx: &mut Cx) {
    let def = cx.def(cx.d);
    if def.node == 0 {
        return;
    }
    if def.kind == K::Impl {
        let i = cx.low.c.implementation(cx.d);
        if let Some((tr, _)) = i.of
            && cx.name(tr) == "Default"
            && cx.crate_of(tr) == "core"
            && let Kind::Adt(t, _) = cx.kind(i.this)
        {
            cx.fact(format!("default {t}"));
        }
        return;
    }
    if cx.from_macro(def.ast) {
        return;
    }
    let loud = |name: &str| name.len() > 2 && name.bytes().all(|c| c.is_ascii_uppercase());
    let parent = cx.def(def.parent);
    match def.kind {
        K::Struct | K::Enum | K::Trait if loud(cx.name(cx.d)) => cx.fact(format!("acronym {}", cx.d)),
        K::TypeAlias if loud(cx.name(cx.d)) && !matches!(parent.kind, K::Impl | K::Trait) => cx.fact(format!("acronym {}", cx.d)),
        K::Variant if loud(cx.name(cx.d)) => cx.fact(format!("acronym {}", cx.d)),
        K::Fn if parent.kind == K::Impl && cx.name(cx.d) == "new" && cx.parts(def.parent)[1] == 0 => new(cx),
        _ => {}
    }
}

/// `pub fn new() -> Self` that another could call as `Default::default`.
fn new(cx: &mut Cx) {
    let def = cx.def(cx.d);
    let parts = cx.parts(cx.d);
    let ast = cx.ast(def.ast);
    let no_params = parts[2] == 0 || ast.list(parts[2]).is_empty();
    // Generics of `new` itself cannot be given to `default`.
    let generic = parts[1] != 0 && !ast.list(ast.nodes[parts[1] as usize].a).is_empty();
    let hidden = around(cx, def.ast, def.node).into_iter().any(|l| ast.list(l).iter().any(|&k| cx.text_or(def.ast, ast.nodes[k as usize].tok + 1) == "doc"));
    if !no_params || generic || hidden || parts[3] == 0 || parts[5] & qual::UNSAFE != 0 {
        return;
    }
    let this = ast.list(ast.nodes[cx.def(def.parent).node as usize].a)[2];
    let ret = tokens(cx, def.ast, parts[3]);
    if ret.len() == 1 && ret[0].1 == "Self" || ret == tokens(cx, def.ast, this) {
        cx.fact(format!("new {}", cx.d));
    }
}

fn finish(cx: &mut Cx, facts: &[Fact]) {
    let numbers = |what: &str| facts.iter().filter_map(|f| f.text.strip_prefix(what)?.parse().ok()).collect::<Vec<u32>>();
    let (names, news, defaults) = (numbers("acronym "), numbers("new "), numbers("default "));
    if names.is_empty() && news.is_empty() {
        return;
    }
    let mut exports = Exports::new(cx, facts).as_library();
    for d in names {
        let def = cx.def(d);
        // What others use keeps its name (`avoid-breaking-exported-api`).
        let item = if def.kind == K::Variant { def.parent } else { d };
        if exports.has(cx, item) {
            continue;
        }
        let text = format!("name `{}` contains a capitalized acronym", cx.name(d));
        cx.emit_in(d, &ACRONYMS, (def.ast, def.node), text, vec![]);
    }
    for d in news {
        let def = cx.def(d);
        let i = cx.low.c.implementation(def.parent);
        if !exports.has(cx, d) || matches!(cx.kind(i.this), Kind::Adt(t, _) if defaults.contains(&t)) {
            continue;
        }
        let this = cx.ast(def.ast).list(cx.ast(def.ast).nodes[cx.def(def.parent).node as usize].a)[2];
        let this = crate::syntax::snippet(cx.low.c.r.s, def.ast, this);
        let text = format!("you should consider adding a `Default` implementation for `{this}`");
        cx.emit_in(d, &NEW_WITHOUT_DEFAULT, (def.ast, def.node), text, vec![]);
    }
}
