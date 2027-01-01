//! `module_inception` and `len_without_is_empty`.

use std::collections::HashMap;

use ftl_resolve::To;
use ftl_syntax::Kind as K;
use ftl_syntax::lex::IDENT;
use ftl_types::ty::Kind;

use crate::exports::Exports;
use crate::{Cx, Fact, Group, Lint, Pass, Rule, lint, syntax};

static MODULE_INCEPTION: Lint = lint("clippy::module_inception", Group::Style);
static LEN_WITHOUT_IS_EMPTY: Lint = lint("clippy::len_without_is_empty", Group::Style);

pub static RULES: &[Rule] = &[
    Rule { lints: &[&MODULE_INCEPTION], pass: Pass::Item(module_inception) },
    Rule { lints: &[&LEN_WITHOUT_IS_EMPTY], pass: Pass::Finish(len_without_is_empty) },
];

fn module_inception(cx: &mut Cx) {
    let def = cx.def(cx.d);
    let parent = cx.def(def.parent);
    if def.kind != K::Mod || parent.kind != K::Mod || cx.name(cx.d) != cx.name(def.parent) || def.node == 0 || cx.from_macro(def.ast) {
        return;
    }
    let tok = syntax::first_token(cx.ast(def.ast), def.node).min(cx.ast(def.ast).nodes[def.node as usize].tok);
    // Without `pub`, the item begins with `mod`, before its name.
    let tok = if tok > 0 && cx.text_or(def.ast, tok - 1) == "mod" { tok - 1 } else { tok };
    cx.emit_at(&MODULE_INCEPTION, (def.ast, def.node), tok, "module has the same name as its containing module", vec![]);
}

/// Whether a function is `fn(&self) -> ..` and nothing else, and what it gives.
fn takes_only_self(cx: &Cx, d: u32) -> Option<u32> {
    let def = cx.def(d);
    let ast = cx.ast(def.ast);
    let parts = cx.parts(d);
    let params = if parts[2] == 0 { &[][..] } else { ast.list(parts[2]) };
    let &[one] = params else { return None };
    let p = ast.nodes[one as usize];
    (p.kind == K::SelfParam && ast.tokens.kind[p.tok as usize] == IDENT && p.a & 1 != 0).then_some(parts[3])
}

/// Whether what `len` gives is a number, maybe in an `Option` or a `Result`.
fn counts(cx: &Cx, d: u32, ret: u32) -> bool {
    let a = cx.def(d).ast;
    let ast = cx.ast(a);
    let res = cx.low.c.r.at(a, ret);
    match res.to() {
        To::Primitive(p) => (3..=14).contains(&p),
        To::Def(t) if matches!(cx.name(t), "Option" | "Result") && ast.nodes[ret as usize].kind == K::Path => {
            let Some(&last) = ast.list(ast.nodes[ret as usize].a).last() else { return false };
            let args = ast.nodes[last as usize].a;
            args != 0 && ast.list(args).first().is_some_and(|&y| matches!(cx.low.c.r.at(a, y).to(), To::Primitive(p) if (3..=14).contains(&p)))
        }
        _ => false,
    }
}

/// The first token of a function item: its visibility, or what stands before the name.
fn start_of_fn(cx: &Cx, d: u32) -> u32 {
    let def = cx.def(d);
    let ast = cx.ast(def.ast);
    let vis = cx.parts(d)[0];
    if vis != 0 {
        return ast.nodes[vis as usize].tok;
    }
    let mut tok = ast.nodes[def.node as usize].tok - 1;
    while tok > 0 && matches!(cx.text_or(def.ast, tok - 1), "const" | "async" | "unsafe" | "extern") {
        tok -= 1;
    }
    tok
}

fn len_without_is_empty(cx: &mut Cx, facts: &[Fact]) {
    let mut exports = Exports::new(cx, facts).as_library();
    let defs: Vec<u32> = cx.defs().collect();
    // Of each type: `len`, `is_empty`, and whether it derefs, which may bring `is_empty`.
    let mut types: HashMap<u32, (Option<u32>, Option<u32>, bool)> = HashMap::new();
    for &d in &defs {
        let def = cx.def(d);
        if cx.def(def.parent).kind != K::Impl {
            continue;
        }
        let i = cx.low.c.implementation(def.parent);
        let this = cx.peel(i.this);
        let Kind::Adt(t, _) = cx.kind(this) else { continue };
        let entry = types.entry(t).or_default();
        match i.of {
            Some((tr, _)) => entry.2 |= cx.name(tr) == "Deref",
            None if def.kind == K::Fn => match cx.name(d) {
                "len" => entry.0 = Some(d),
                "is_empty" => entry.1 = Some(d),
                _ => {}
            },
            None => {}
        }
    }
    let mut types: Vec<_> = types.into_iter().collect();
    types.sort_unstable_by_key(|t| t.0);
    for (t, (len, is_empty, derefs)) in types {
        let Some(len) = len else { continue };
        if derefs || cx.def(len).node == 0 || cx.from_macro(cx.def(len).ast) || !exports.has(cx, len) || takes_only_self(cx, len).is_none_or(|r| r == 0 || !counts(cx, len, r)) || cx.allows(t, &LEN_WITHOUT_IS_EMPTY) {
            continue;
        }
        let what = match is_empty {
            None => "no",
            Some(e) if cx.parts(e)[0] == 0 => "a private",
            Some(_) => continue,
        };
        let kind = if cx.def(t).kind == K::Enum { "enum" } else { "struct" };
        let article = if what == "no" { "no" } else { "a private" };
        let text = format!("{kind} `{}` has a public `len` method, but {article} `is_empty` method", cx.name(t));
        let tok = start_of_fn(cx, len);
        cx.emit_of(len, &LEN_WITHOUT_IS_EMPTY, (cx.def(len).ast, cx.def(len).node), tok, text, vec![]);
    }
    for &d in &defs {
        let def = cx.def(d);
        if def.kind != K::Trait || def.node == 0 || cx.from_macro(def.ast) || !exports.has(cx, d) {
            continue;
        }
        let parts = cx.parts(d);
        // A trait that it needs may have `is_empty`.
        if parts[2] != 0 && !cx.ast(def.ast).list(parts[2]).is_empty() {
            continue;
        }
        let member = |name: &str| defs.iter().copied().find(|&m| cx.def(m).parent == d && cx.def(m).kind == K::Fn && cx.name(m) == name);
        let (len, is_empty) = (member("len"), member("is_empty"));
        if len.is_none_or(|l| takes_only_self(cx, l).is_none_or(|r| r == 0 || !counts(cx, l, r))) || is_empty.is_some() {
            continue;
        }
        let text = format!("trait `{}` has a `len` method but no (possibly inherited) `is_empty` method", cx.name(d));
        let ast = cx.ast(def.ast);
        let tok = if parts[0] != 0 { ast.nodes[parts[0] as usize].tok } else { ast.nodes[def.node as usize].tok - 1 };
        cx.emit_of(d, &LEN_WITHOUT_IS_EMPTY, (def.ast, def.node), tok, text, vec![]);
    }
}
