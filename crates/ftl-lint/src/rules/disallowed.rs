//! What `clippy.toml` says is not to be used: `disallowed-methods`, `disallowed-types` and `disallowed-macros`.
//!
//! Methods and types are found by what the path stands for in the crate, so that a `use` under another name
//! does not hide them; macros by the end of their path as it is written.

use ftl_expand::BY_TOKEN;
use ftl_syntax::Kind as K;
use ftl_types::tree::Tree;
use ftl_types::ty::Kind;

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint, syntax};

static METHODS: Lint = lint("clippy::disallowed_methods", Group::Style);
static TYPES: Lint = lint("clippy::disallowed_types", Group::Style);
static MACROS: Lint = lint("clippy::disallowed_macros", Group::Style);

pub static RULES: &[Rule] = &[Rule { lints: &[&METHODS], pass: Pass::Body(methods) }, Rule { lints: &[&TYPES, &MACROS], pass: Pass::Item(written) }];

/// What a configured path stands for here: the definition, or a type with the name of one of its methods.
fn find(cx: &mut Cx, path: &str) -> Option<(u32, Option<u32>)> {
    let s = cx.low.c.r.s;
    let segments: Option<Vec<u32>> = path.trim_start_matches("::").split("::").map(|n| s.names.find(n.as_bytes())).collect();
    let segments = segments?;
    let krate = cx.krate();
    if let Some(d) = cx.low.c.r.named(krate, &segments) {
        return Some((d, None));
    }
    let (&last, front) = segments.split_last()?;
    Some((cx.low.c.r.named(krate, front)?, Some(last)))
}

fn said(reason: &str) -> Vec<((u32, u32), String)> {
    if reason.is_empty() { vec![] } else { vec![(NOWHERE, format!("note: {reason}"))] }
}

fn methods(cx: &mut Cx, tree: &Tree) {
    let settings = cx.settings;
    if settings.disallowed_methods.is_empty() {
        return;
    }
    let wanted: Vec<_> = settings.disallowed_methods.iter().filter_map(|(path, why)| Some((find(cx, path)?, path, why))).collect();
    if wanted.is_empty() {
        return;
    }
    for (k, x) in tree.exprs.iter().enumerate() {
        let Kind::FnDef(d, _) = cx.kind(x.ty) else { continue };
        let (a, node) = tree.spans[k];
        let kind = cx.ast(a).nodes[node as usize].kind;
        // The path that names it, or the call of a method.
        if !matches!(kind, K::Path | K::Method) || cx.from_macro(a) {
            continue;
        }
        let def = cx.def(d);
        let mut hit = None;
        for &((of, name), path, why) in &wanted {
            let is = match name {
                None => of == d,
                // A method of an `impl` of the type, not of a trait.
                Some(name) => {
                    def.name == name && cx.def(def.parent).kind == K::Impl && {
                        let i = cx.low.c.implementation(def.parent);
                        let (this, of_trait) = (i.this, i.of.is_some());
                        !of_trait && matches!(cx.kind(cx.peel(this)), Kind::Adt(t, _) if t == of)
                    }
                }
            };
            if is {
                hit = Some((path, why));
            }
        }
        if let Some((path, why)) = hit {
            let at = (a, if kind == K::Method { node | BY_TOKEN } else { node });
            cx.emit(&METHODS, at, format!("use of a disallowed method `{path}`"), said(why));
        }
    }
}

/// Types in signatures and annotations and in `use`, and calls of macros.
fn written(cx: &mut Cx) {
    let settings = cx.settings;
    if settings.disallowed_types.is_empty() && settings.disallowed_macros.is_empty() {
        return;
    }
    let def = cx.def(cx.d);
    if def.node == 0 || matches!(def.kind, K::Mod | K::File) || cx.from_macro(def.ast) {
        return;
    }
    let types: Vec<_> = settings.disallowed_types.iter().filter_map(|(path, why)| Some((find(cx, path)?, path, why))).collect();
    let (a, ast) = (def.ast, cx.ast(def.ast));
    let mut found = vec![];
    syntax::walk(ast, def.node, &mut |x| {
        let n = ast.nodes[x as usize];
        // What is in it has a definition of its own, and what `cfg` removed is not there.
        if x != def.node && super::names::is_item(n.kind) || n.kind == K::With && cx.low.c.r.strip(a, x).is_none() {
            return false;
        }
        match n.kind {
            K::Path if !types.is_empty() => {
                let res = cx.low.c.r.at(a, x);
                if res.rest() == 0
                    && let ftl_resolve::To::Def(d) = res.to()
                    && let Some(&(_, path, why)) = types.iter().find(|t| t.0 == (d, None))
                {
                    found.push((&TYPES, x, format!("use of a disallowed type `{path}`"), why));
                }
            }
            K::MacroCall if n.a != 0 => {
                let path = ast.nodes[n.a as usize];
                if path.kind == K::Path {
                    let written: Vec<&str> = ast.list(path.a).iter().map(|&s| cx.text(a, ast.nodes[s as usize].tok)).collect();
                    let is = |of: &str| of.split("::").collect::<Vec<_>>().ends_with(&written);
                    if let Some((path, why)) = settings.disallowed_macros.iter().find(|m| is(&m.0)) {
                        found.push((&MACROS, x, format!("use of a disallowed macro `{path}`"), why));
                    }
                }
            }
            _ => {}
        }
        true
    });
    for (lint, x, message, why) in found {
        cx.emit(lint, (a, x), message, said(why));
    }
}
