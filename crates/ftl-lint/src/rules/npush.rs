//! `vec_init_then_push` and `swap_ptr_to_ref`.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, P, Stmt, Tree};
use ftl_types::ty::Kind;

use super::bcommon::node;
use crate::{Cx, Group, Lint, MethodOf, Pass, Rule, lint, parents};

static PUSH: Lint = lint("clippy::vec_init_then_push", Group::Perf);
static SWAP: Lint = lint("clippy::swap_ptr_to_ref", Group::Complexity);

pub static RULES: &[Rule] = &[
    Rule { lints: &[&PUSH], pass: Pass::Body(init_then_push) },
    Rule { lints: &[&SWAP], pass: Pass::Body(swap) },
];

/// The name of the function of `Vec` or `Default` that a call is of.
fn called_name<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, x: Id) -> Option<(&'a str, Vec<Id>)> {
    let E::Call(f, ref args) = tree.exprs[x as usize].e else { return None };
    let d = cx.called(tree, f)?;
    matches!(cx.crate_of(d), "core" | "alloc" | "std").then(|| (cx.name(d), args.to_vec()))
}

/// `Vec::new()` and the like: the constant capacity, which the pushes have to reach.
fn created(cx: &mut Cx, tree: &Tree, x: Id) -> Option<u64> {
    if !matches!(cx.adt(tree.exprs[x as usize].ty), Some(("Vec", "alloc"))) || node(cx, tree, x).1.kind != K::Call {
        return None;
    }
    match called_name(cx, tree, x)? {
        ("new" | "default", args) if args.is_empty() => Some(0),
        ("with_capacity", args) => {
            let E::Int(n) = tree.exprs[*args.first()? as usize].e else { return None };
            u64::try_from(n.get()).ok()
        }
        _ => None,
    }
}

/// `v.push(x)`: the local.
fn pushed(cx: &mut Cx, tree: &Tree, x: Id) -> Option<u32> {
    let (name, args) = called_name(cx, tree, x)?;
    if name != "push" || args.len() != 2 || node(cx, tree, x).1.kind != K::Method {
        return None;
    }
    let E::Ref(true, on) = tree.exprs[args[0] as usize].e else { return None };
    match tree.exprs[on as usize].e {
        E::Local(l) => Some(l),
        _ => None,
    }
}

fn init_then_push(cx: &mut Cx, tree: &Tree) {
    let mut up = None;
    for x in &tree.exprs {
        let E::Block(ref stmts, _) = x.e else { continue };
        let mut k = 0;
        while k < stmts.len() {
            let start = match stmts[k] {
                Stmt::Let(pat, Some(init), None) => match tree.pats[pat as usize].p {
                    P::Bind(local, ftl_types::tree::By::Value, None) => created(cx, tree, init).map(|n| (local, n, tree.pat_spans[pat as usize], init)),
                    _ => None,
                },
                Stmt::Expr(e) => match tree.exprs[e as usize].e {
                    E::Assign(to, value) => match tree.exprs[to as usize].e {
                        E::Local(local) => created(cx, tree, value).map(|n| (local, n, tree.spans[e as usize], value)),
                        _ => None,
                    },
                    _ => None,
                },
                _ => None,
            };
            k += 1;
            let Some((local, needed, (a, place), init)) = start else { continue };
            let is_let = matches!(stmts[k - 1], Stmt::Let(..));
            let (mut found, mut last) = (0u64, init);
            while let Some(&Stmt::Expr(e)) = stmts.get(k)
                && pushed(cx, tree, e) == Some(local)
                && !cx.from_macro(tree.spans[e as usize].0)
            {
                (found, last) = (found + 1, e);
                k += 1;
            }
            if found == 0 || found < needed || cx.from_macro(a) {
                continue;
            }
            // `let` itself is where the message goes.
            let ast = cx.ast(a);
            let mut at = (a, place);
            if is_let {
                let mut tok = ast.nodes[place as usize].tok;
                while tok > 0 && cx.text_or(a, tok) != "let" {
                    tok -= 1;
                }
                at = super::bcommon::let_at(cx, a, tok);
            }
            // A few pushes, and then more are added: the `vec![]` would be grown right after.
            if found <= if needed == 0 { 3 } else { needed } {
                let up = up.get_or_insert_with(|| parents(tree));
                if grown_later(tree, up, local, last) {
                    continue;
                }
            }
            cx.emit(&PUSH, at, "calls to `push` immediately after creation", vec![]);
        }
    }
}

/// Whether the first use after `last` that may change the vector is a method that takes `&mut Vec`.
fn grown_later(tree: &Tree, up: &[Id], local: u32, last: Id) -> bool {
    for k in last + 1..tree.exprs.len() as Id {
        if !matches!(tree.exprs[k as usize].e, E::Local(l) if l == local) {
            continue;
        }
        let p = up[k as usize];
        if p == Id::MAX {
            continue;
        }
        match tree.exprs[p as usize].e {
            E::Assign(to, _) if to == k => return false,
            E::Ref(true, _) => return true,
            _ => {}
        }
    }
    false
}

/// `std::mem::swap(&mut *p, &mut *q)`
fn swap(cx: &mut Cx, tree: &Tree) {
    for (k, x) in tree.exprs.iter().enumerate() {
        let E::Call(f, ref args) = x.e else { continue };
        if args.len() != 2 {
            continue;
        }
        let at = tree.spans[k];
        if cx.from_macro(at.0) || node(cx, tree, k as Id).1.kind != K::Call {
            continue;
        }
        let Some(d) = cx.called(tree, f) else { continue };
        if cx.name(d) != "swap" || cx.crate_of(d) != "core" || cx.method_of(d).is_some_and(|m| matches!(m, MethodOf::Type(_))) {
            continue;
        }
        if cx.name(cx.def(d).parent) != "mem" {
            continue;
        }
        // As written: the tree may have gone through a reborrow.
        let (a, n) = node(cx, tree, k as Id);
        let ast = cx.ast(a);
        if n.b == 0 {
            continue;
        }
        let written = ast.list(n.b);
        let from_pointer = written.iter().any(|&w| {
            let w = ast.nodes[w as usize];
            if w.kind != K::RefMut || ast.nodes[w.a as usize].kind != K::Deref {
                return false;
            }
            let pointer = ast.nodes[w.a as usize].a;
            tree.spans.iter().enumerate().any(|(e, s)| *s == (a, pointer) && matches!(cx.kind(tree.exprs[e].ty), Kind::Ptr(..)))
        });
        if from_pointer {
            let notes = vec![(crate::NOWHERE, "note: at least one parameter is derived from a pointer and may overlap with the other, causing undefined behavior".into())];
            cx.emit(&SWAP, at, "call to `core::mem::swap` with a parameter derived from a raw pointer", notes);
        }
    }
}
