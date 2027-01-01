//! `only_used_in_recursion`: a parameter that only goes back into the function.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, P, Stmt, Tree};
use ftl_types::ty::Kind;

use crate::{Cx, Group, Lint, Pass, Rule, lint, parents};

static ONLY_RECURSION: Lint = lint("clippy::only_used_in_recursion", Group::Complexity);

pub static RULES: &[Rule] = &[Rule { lints: &[&ONLY_RECURSION], pass: Pass::Body(only_in_recursion) }];

/// Whether the call is of the function itself, with the same `Self`.
fn recursive(cx: &mut Cx, tree: &Tree, f: Id) -> bool {
    let Some(d) = cx.called(tree, f) else { return false };
    let Kind::FnDef(_, generics) = cx.kind(tree.exprs[f as usize].ty) else { return false };
    let this = cx.low.c.t.get(generics).first().copied();
    if d == cx.d {
        // The default body of a trait calls itself only with its own `Self`.
        let of_trait = cx.def(cx.def(d).parent).kind == K::Trait;
        return !of_trait || this.is_some_and(|t| matches!(cx.kind(t), Kind::Param(0, _)));
    }
    // In an impl of a trait, the call names the method of the trait.
    let (def, own) = (cx.def(d), cx.def(cx.d));
    if cx.def(def.parent).kind != K::Trait || cx.def(own.parent).kind != K::Impl || def.name != own.name {
        return false;
    }
    let of = cx.low.c.implementation(own.parent);
    let Some(this) = this else { return false };
    of.of.as_ref().is_some_and(|t| t.0 == def.parent) && this == of.this
}

/// Where a use of the parameter goes: `Ok(Some(i))` into the `i`th argument of a recursion, `Ok(None)`
/// nowhere, `Err` somewhere else.
fn follow(cx: &mut Cx, tree: &Tree, up: &[Id], local: u32, mut x: Id) -> Result<Option<usize>, ()> {
    let prim = |cx: &Cx, y: Id| matches!(cx.kind(tree.exprs[y as usize].ty), Kind::Prim(_));
    loop {
        let p = up[x as usize];
        if p == Id::MAX {
            return Err(());
        }
        match tree.exprs[p as usize].e {
            E::Call(f, ref args) => {
                return match args.iter().position(|&a| a == x) {
                    Some(k) if recursive(cx, tree, f) => Ok(Some(k)),
                    _ => Err(()),
                };
            }
            E::Block(ref stmts, end) => {
                return match end != Some(x) && stmts.iter().any(|s| matches!(s, Stmt::Expr(y) if *y == x)) {
                    true => Ok(None),
                    false => Err(()),
                };
            }
            E::Assign(to, v) | E::AssignOp(_, to, v) => {
                let own = matches!(tree.exprs[to as usize].e, E::Local(l) if l == local);
                return if to == x || v == x && own { Ok(None) } else { Err(()) };
            }
            E::Bin(_, a, b) if prim(cx, a) && prim(cx, b) => x = p,
            E::Not(a) | E::Neg(a) if prim(cx, a) => x = p,
            E::Ref(..) | E::Cast(_) | E::Coerce(_) | E::Deref(_) => x = p,
            E::Field(y, _) if !matches!(tree.exprs[y as usize].e, E::Deref(_) | E::OverDeref(_)) => x = p,
            _ => return Err(()),
        }
    }
}

fn only_in_recursion(cx: &mut Cx, tree: &Tree) {
    let def = cx.def(cx.d);
    if def.kind != K::Fn || def.node == 0 || cx.from_macro(def.ast) {
        return;
    }
    let calls = tree.exprs.iter().any(|x| matches!(x.e, E::Call(f, _) if recursive(cx, tree, f)));
    if !calls {
        return;
    }
    let up = parents(tree);
    // For each parameter: where its uses go, or `None` if it is used otherwise or not at all.
    let params: Vec<Option<Vec<usize>>> = tree
        .params
        .iter()
        .map(|&(p, _)| {
            let P::Bind(local, _, None) = tree.pats[p as usize].p else { return None };
            let mut into = vec![];
            let mut used = false;
            for k in 0..tree.exprs.len() as Id {
                if matches!(tree.exprs[k as usize].e, E::Local(l) if l == local) {
                    match follow(cx, tree, &up, local, k) {
                        Ok(Some(i)) => (into.push(i), used = true).1,
                        Ok(None) => {}
                        Err(()) => return None,
                    }
                }
            }
            used.then_some(into)
        })
        .collect();
    for (k, &(p, _)) in tree.params.iter().enumerate() {
        // All that it reaches through recursion has to be used for nothing else.
        let mut seen = vec![k];
        let mut left = vec![k];
        let mut only = params[k].is_some();
        while let Some(x) = left.pop() {
            let Some(into) = params.get(x).and_then(|p| p.as_ref()) else {
                only = false;
                break;
            };
            for &i in into {
                if !seen.contains(&i) {
                    seen.push(i);
                    left.push(i);
                }
            }
        }
        if !only {
            continue;
        }
        let (a, node) = tree.pat_spans[p as usize];
        let n = cx.ast(a).nodes[node as usize];
        let tok = match n.kind {
            K::Bind => n.tok,
            K::Path => cx.ast(a).nodes[cx.ast(a).list(n.a)[0] as usize].tok,
            _ => continue,
        };
        let name = cx.text_or(a, tok);
        if name.is_empty() || name == "self" || name.starts_with('_') {
            continue;
        }
        let at = (u32::MAX, cx.low.c.r.s.token_at(a, tok));
        cx.emit(&ONLY_RECURSION, at, "parameter is only used in recursion", vec![]);
    }
}
