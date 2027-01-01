//! `async` without `await`, `Default::default()` and uses of what `_` says is not used.

use std::collections::HashSet;

use ftl_resolve::To;
use ftl_syntax::Kind as K;
use ftl_syntax::parse::qual;
use ftl_types::tree::{E, Tree};
use ftl_types::ty::Kind;

use crate::{Cx, Fact, Group, Lint, NOWHERE, Pass, Rule, exprs, lint, syntax};

static ASYNC: Lint = lint("clippy::unused_async", Group::Pedantic);
static DEFAULT: Lint = lint("clippy::default_trait_access", Group::Pedantic);
static UNDERSCORE: Lint = lint("clippy::used_underscore_binding", Group::Pedantic);

pub static RULES: &[Rule] = &[
    Rule { lints: &[&ASYNC], pass: Pass::Finish(unused_async) },
    Rule { lints: &[], pass: Pass::Body(taken_as_values) },
    Rule { lints: &[&DEFAULT, &UNDERSCORE], pass: Pass::Body(accesses) },
];

/// The `async fn`s that a body names without calling them: something may need them to be `async`.
fn taken_as_values(cx: &mut Cx, tree: &Tree) {
    let callees: HashSet<u32> = tree.exprs.iter().filter_map(|x| match x.e { E::Call(f, _) => Some(f), _ => None }).collect();
    for (k, x) in tree.exprs.iter().enumerate() {
        let at = tree.spans[k];
        if matches!(x.e, E::Fn)
            && !callees.contains(&(k as u32))
            && cx.ast(at.0).nodes[at.1 as usize].kind == K::Path
            && let Kind::FnDef(d, _) = cx.kind(x.ty)
            && cx.def(d).krate == cx.krate()
        {
            cx.fact(format!("asvalue {d}"));
        }
    }
}

fn unused_async(cx: &mut Cx, facts: &[Fact]) {
    let values: HashSet<u32> = facts.iter().filter_map(|f| f.text.strip_prefix("asvalue ")?.parse().ok()).collect();
    let defs: Vec<u32> = cx.defs().collect();
    let root = cx.low.c.r.roots[cx.krate() as usize];
    for d in defs {
        let def = cx.def(d);
        let parent = cx.def(def.parent);
        let of_trait = parent.kind == K::Trait || parent.kind == K::Impl && cx.parts(def.parent)[1] != 0;
        if def.kind != K::Fn || of_trait || values.contains(&d) || cx.from_macro(def.ast) || cx.derived(def.ast) {
            continue;
        }
        let parts = cx.parts(d);
        let (body, qualifiers) = (parts[4], parts[5]);
        if qualifiers & qual::ASYNC == 0 || body == 0 {
            continue;
        }
        let ast = cx.ast(def.ast);
        let mut awaits = false;
        syntax::walk(ast, body, &mut |x| {
            let n = ast.nodes[x as usize];
            awaits |= n.kind == K::Await;
            // An `await` in an `async` block is the block's own.
            let other = n.kind == K::Block && n.b != 0 && cx.text_or(def.ast, n.b) == "async" || matches!(n.kind, K::Fn | K::Impl);
            !other
        });
        let text = syntax::snippet(cx.low.c.r.s, def.ast, body);
        // A macro may await, and what is yet to be written will.
        if awaits || text.contains("await") && !text.contains("async") || text.contains("todo!(") || text.contains("unimplemented!(") {
            continue;
        }
        cx.d = d;
        let tok = ast.nodes[def.node as usize].tok;
        let mut first = tok;
        while first > 0 && matches!(cx.text_or(def.ast, first - 1), "fn" | "async" | "const" | "unsafe" | "pub") {
            first -= 1;
        }
        let v = crate::exports::Exports::visibility(cx, d);
        let start = if v != 0 { (def.ast, v) } else { (u32::MAX, cx.low.c.r.s.token_at(def.ast, first)) };
        let help = vec![(NOWHERE, "help: consider removing the `async` from this function".to_string())];
        cx.emit_shown(&ASYNC, (def.ast, def.node), start, "unused `async` for function with no await statements", help);
    }
    cx.d = root;
}

fn accesses(cx: &mut Cx, tree: &Tree) {
    if cx.derived(cx.def(cx.d).ast) {
        return;
    }
    let written = exprs::written(tree);
    let bases: HashSet<(u32, u32)> = exprs::own_nodes(cx)
        .into_iter()
        .filter_map(|(a, x)| {
            let n = cx.ast(a).nodes[x as usize];
            (n.kind == K::Base).then_some((a, n.a))
        })
        .collect();
    // Any step at a node: with adjustments there are several.
    let refs: HashSet<(u32, u32)> = tree.exprs.iter().zip(&tree.spans).filter(|(e, _)| matches!(cx.kind(e.ty), Kind::Ref(..))).map(|p| *p.1).collect();
    let phantoms: HashSet<(u32, u32)> =
        tree.exprs.iter().zip(&tree.spans).filter(|(e, _)| matches!(cx.kind(e.ty), Kind::Adt(d, _) if cx.name(d) == "PhantomData")).map(|p| *p.1).collect();
    // What is only written to is not used.
    let assigned: HashSet<(u32, u32)> = exprs::own_nodes(cx)
        .into_iter()
        .filter_map(|(a, x)| {
            let ast = cx.ast(a);
            let n = ast.nodes[x as usize];
            if !matches!(n.kind, K::Assign | K::AssignOp) {
                return None;
            }
            // `a += 1` of a primitive reads `a` to no other end.
            let primitive = written.get(&(a, n.a)).is_some_and(|&e| matches!(cx.kind(tree.exprs[e as usize].ty), Kind::Prim(p) if p != 2));
            if n.kind == K::AssignOp && !primitive {
                return None;
            }
            let mut root = n.a;
            while ast.nodes[root as usize].kind == K::FieldOf {
                root = ast.nodes[root as usize].a;
                // Through a reference the local is read.
                if refs.contains(&(a, root)) {
                    return None;
                }
            }
            Some((a, root))
        })
        .collect();
    for (k, x) in tree.exprs.iter().enumerate() {
        let at = tree.spans[k];
        if cx.from_macro(at.0) || assigned.contains(&at) {
            continue;
        }
        let ast = cx.ast(at.0);
        let n = ast.nodes[at.1 as usize];
        match n.kind {
            K::Call if matches!(x.e, E::Call(..) | E::CallTrait(..)) && ast.list(n.b).is_empty() => {
                let callee = ast.nodes[n.a as usize];
                if callee.kind != K::Path || callee.b != 0 {
                    continue;
                }
                // Named through the trait, as `Default::default`, and not through the type.
                let named = cx.low.c.r.at(at.0, n.a);
                let through_trait = named.rest() == 0
                    && matches!(named.to(), To::Def(d) if cx.name(d) == "default" && cx.name(cx.def(d).parent) == "Default" && cx.def(cx.def(d).parent).kind == K::Trait);
                // What fills up a struct is left alone.
                if !through_trait || bases.contains(&at) {
                    continue;
                }
                if let Kind::Adt(d, _) = cx.kind(x.ty) {
                    let name = format!("{}::default()", cx.name(d));
                    cx.emit(&DEFAULT, at, format!("calling `{name}` is more clear than this expression"), vec![(NOWHERE, "help: try".into())]);
                }
            }
            K::Path if n.b == 0 => {
                let list = ast.list(n.a);
                if list.len() == 1 && matches!(cx.low.c.r.at(at.0, at.1).to(), To::Local(_)) && marked(cx.text(at.0, ast.nodes[list[0] as usize].tok)) {
                    used(cx, at, cx.text(at.0, ast.nodes[list[0] as usize].tok));
                }
            }
            K::FieldOf if written.contains_key(&at) && !phantoms.contains(&at) && marked(cx.text_or(at.0, n.tok)) => used(cx, at, cx.text(at.0, n.tok)),
            _ => {}
        }
    }
}

/// One `_` and no second.
fn marked(name: &str) -> bool {
    name.strip_prefix('_').is_some_and(|rest| !rest.is_empty() && !rest.starts_with('_'))
}

fn used(cx: &mut Cx, at: (u32, u32), name: &str) {
    let text = format!("used binding `{name}` which is prefixed with an underscore. A leading underscore signals that a binding will not be used");
    let shown = exprs::start(cx, at.0, at.1);
    cx.emit_shown(&UNDERSCORE, at, shown, text, vec![]);
}
