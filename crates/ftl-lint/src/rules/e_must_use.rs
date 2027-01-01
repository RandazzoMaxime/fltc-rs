//! Exported functions whose result is all they do.

use std::collections::HashSet;

use ftl_syntax::Kind as K;
use ftl_syntax::lex::IDENT;
use ftl_types::infer::Tri;
use ftl_types::tree::{E, Id, P, Tree};
use ftl_types::ty::{Kind, Ty};

use super::let_underscore::empty;
use crate::exports::Exports;
use crate::{Cx, Fact, Group, Lint, NOWHERE, Pass, Rule, lint};

static CANDIDATE: Lint = lint("clippy::must_use_candidate", Group::Pedantic);

pub static RULES: &[Rule] = &[Rule { lints: &[&CANDIDATE], pass: Pass::Body(effects) }, Rule { lints: &[&CANDIDATE], pass: Pass::Finish(candidates) }];

/// Whether a value of the type lets a callee change something.
fn mutable(cx: &mut Cx, t: Ty, depth: u32) -> bool {
    if depth > 8 {
        return true;
    }
    match cx.kind(t) {
        Kind::Prim(_) => false,
        Kind::Adt(d, l) => {
            let freeze = cx.low.c.lang.freeze;
            let shared = matches!(cx.name(d), "Rc" | "Arc") && matches!(cx.crate_of(d), "alloc");
            cx.low.c.has_auto(freeze, t) != Tri::Yes || shared && cx.low.c.t.get(l).to_vec().into_iter().any(|a| mutable(cx, a, depth + 1))
        }
        Kind::Tuple(l) => cx.low.c.t.get(l).to_vec().into_iter().any(|a| mutable(cx, a, depth + 1)),
        Kind::Array(x, _) | Kind::Slice(x) => mutable(cx, x, depth + 1),
        Kind::Ref(m, x) | Kind::Ptr(m, x) => m || mutable(cx, x, depth + 1),
        _ => true,
    }
}

/// Leaves a fact for a function that takes something it can change, or that changes a static.
fn effects(cx: &mut Cx, tree: &Tree) {
    if cx.def(cx.d).kind != K::Fn {
        return;
    }
    let mut changes = tree.params.iter().any(|&(p, t)| !matches!(tree.pats[p as usize].p, P::Wild) && mutable(cx, t, 0));
    let mut left: Vec<Id> = vec![];
    for x in &tree.exprs {
        match &x.e {
            E::Assign(to, _) | E::AssignOp(_, to, _) => left.push(*to),
            E::Ref(true, to) => left.push(*to),
            E::Call(_, args) | E::CallTrait(_, _, args) => {
                for &a in args {
                    let at = tree.spans.get(a as usize).copied();
                    let path = at.is_some_and(|(f, n)| cx.ast(f).nodes[n as usize].kind == K::Path && !matches!(cx.low.c.r.at(f, n).to(), ftl_resolve::To::Local(_)));
                    if path && !changes {
                        changes = mutable(cx, tree.exprs[a as usize].ty, 0);
                    }
                }
            }
            _ => {}
        }
    }
    changes |= left.into_iter().any(|mut x| {
        loop {
            match tree.exprs[x as usize].e {
                E::Field(of, _) | E::Index(of, _) | E::OverDeref(of) | E::Deref(of) => x = of,
                E::Static(_) => break true,
                _ => break false,
            }
        }
    });
    if changes {
        cx.fact(format!("effects {}", cx.d));
    }
}

fn attribute(cx: &Cx, d: u32, words: &[&str]) -> bool {
    let def = cx.def(d);
    let mut found = false;
    if def.attrs != 0 {
        let ast = cx.ast(def.ast);
        cx.low.c.r.s.attributes(def.krate as usize, ast, def.attrs, |k| {
            // `#[unsafe(no_mangle)]` names it behind the bracket.
            let k = if cx.text_or(def.ast, k as u32) == "unsafe" { k + 2 } else { k };
            found |= ast.tokens.kind[k] == IDENT && words.contains(&cx.text(def.ast, k as u32));
        });
    }
    found
}

/// Whether to drop a value of the type is warned of anyway.
fn used_anyway(cx: &mut Cx, t: Ty, depth: u32) -> bool {
    if depth > 8 {
        return true;
    }
    match cx.kind(t) {
        Kind::Never => true,
        Kind::Adt(d, l) => {
            // A `Result` that cannot fail is only as much of one as what it holds.
            if cx.name(d) == "Result"
                && let [ok, err] = cx.low.c.t.get(l)[..]
                && empty(cx, err)
            {
                return used_anyway(cx, ok, depth + 1);
            }
            let boxed = matches!(cx.name(d), "Box" | "Pin") && matches!(cx.crate_of(d), "alloc" | "core");
            attribute(cx, d, &["must_use"]) || boxed && cx.low.c.t.get(l).first().copied().is_some_and(|a| used_anyway(cx, a, depth + 1))
        }
        Kind::Tuple(l) => cx.low.c.t.get(l).to_vec().into_iter().any(|a| used_anyway(cx, a, depth + 1)),
        Kind::Array(x, _) => used_anyway(cx, x, depth + 1),
        Kind::Dyn(d, ..) => attribute(cx, d, &["must_use"]),
        k @ Kind::Opaque(..) => cx.low.c.alias_bounds(k).traits.clone().into_iter().any(|b| attribute(cx, b.0, &["must_use"])),
        // Not known here: nothing is said.
        Kind::Anon(..) | Kind::Error => true,
        _ => false,
    }
}

fn candidates(cx: &mut Cx, facts: &[Fact]) {
    let changes: HashSet<u32> = facts.iter().filter_map(|f| f.text.strip_prefix("effects ")?.parse().ok()).collect();
    let mut exports = Exports::new(cx, facts).as_library();
    let defs: Vec<u32> = cx.defs().collect();
    let root = cx.low.c.r.roots[cx.krate() as usize];
    for d in defs {
        let def = cx.def(d);
        let parent = cx.def(def.parent);
        let of_trait_impl = parent.kind == K::Impl && cx.parts(def.parent)[1] != 0;
        if def.kind != K::Fn || of_trait_impl || changes.contains(&d) || cx.from_macro(def.ast) || cx.derived(def.ast) {
            continue;
        }
        let parts = cx.parts(d);
        let (ret, body, qualifiers) = (parts[3], parts[4], parts[5]);
        // What an `async` function returns is a future.
        if ret == 0 || body == 0 || qualifiers & ftl_syntax::parse::qual::ASYNC != 0 || def.parent == root && cx.name(d) == "main" {
            continue;
        }
        cx.d = d;
        if !Exports::is_public(cx, d) || !exports.has(cx, d) || attribute(cx, d, &["must_use", "no_mangle", "proc_macro", "proc_macro_derive", "proc_macro_attribute"]) {
            continue;
        }
        let out = cx.low.c.sig(d).ret;
        if matches!(cx.kind(out), Kind::Tuple(l) if cx.low.c.t.get(l).is_empty()) || used_anyway(cx, out, 0) {
            continue;
        }
        let ast = cx.ast(def.ast);
        let at = (u32::MAX, cx.low.c.r.s.token_at(def.ast, ast.nodes[def.node as usize].tok));
        let what = if matches!(parent.kind, K::Impl | K::Trait) { "method" } else { "function" };
        let help = vec![(NOWHERE, "help: add the attribute".to_string())];
        cx.emit_shown(&CANDIDATE, (def.ast, def.node), at, format!("this {what} could have a `#[must_use]` attribute"), help);
    }
    cx.d = root;
}
