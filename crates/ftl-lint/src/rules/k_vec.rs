//! `useless_vec`: a `vec![..]` that is only used as a slice or iterated over.

use std::collections::HashSet;

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, P, Stmt, Tree};
use ftl_types::ty::Kind;

use super::mutil::is_copy;
use crate::{At, Cx, Group, Lint, Pass, Rule, expr, lint, macros};

static USELESS_VEC: Lint = lint("clippy::useless_vec", Group::Perf);

pub static RULES: &[Rule] = &[Rule { lints: &[&USELESS_VEC], pass: Pass::Body(useless_vec) }];

/// The default of `too-large-for-stack`.
const TOO_LARGE: i128 = 200;

fn useless_vec(cx: &mut Cx, tree: &Tree) {
    let calls: Vec<macros::Call> = macros::calls(cx, tree).into_iter().filter(|c| c.name == "vec" && matches!(&*c.of, "std" | "alloc") && c.outer).collect();
    if calls.is_empty() {
        return;
    }
    let walk = expr::walk(cx, tree);
    let mut said: HashSet<At> = HashSet::new();
    for c in &calls {
        // The outermost expression that the expansion wrote.
        let Some(&x) = walk.order.iter().find(|&&x| tree.spans[x as usize].0 == c.tree && walk.parent(x).is_none_or(|p| tree.spans[p as usize].0 != c.tree)) else { continue };
        let borrowed = walk.parent(x).filter(|&p| matches!(tree.exprs[p as usize].e, E::Ref(..)) && tree.spans[p as usize] != tree.spans[x as usize] && expr::node(cx, tree, p) == K::Ref && expr::written(cx, tree, p));
        let e = borrowed.unwrap_or(x);
        let (to_slice, size) = match usage(cx, tree, &walk, e) {
            Some(u) => u,
            None => continue,
        };
        let t = &cx.ast(c.at.0).tokens;
        let open = c.open as usize;
        let mut k = open + 1;
        let mut repeat = false;
        while t.kind.get(open).is_some_and(|b| matches!(b, b'(' | b'[' | b'{')) && k < t.data[open] as usize {
            match t.kind[k] {
                b'(' | b'[' | b'{' => k = t.data[k] as usize,
                b';' => repeat = true,
                _ => {}
            }
            k += 1;
        }
        let length = if repeat {
            let from_elem = expr::subtree(cx, tree, x).into_iter().find_map(|y| match tree.exprs[y as usize].e {
                E::Call(f, ref args) if args.len() == 2 && cx.called(tree, f).is_some_and(|d| cx.name(d) == "from_elem") => Some((args[0], args[1])),
                _ => None,
            });
            let Some((elem, len)) = from_elem else { continue };
            if !is_copy(cx, tree.exprs[elem as usize].ty) {
                continue;
            }
            let Some(n) = expr::int(cx, tree, len) else { continue };
            n
        } else {
            macros::arguments(cx, c).len() as i128
        };
        let size = if to_slice { 16 } else { size };
        if length.saturating_mul(size) > TOO_LARGE {
            continue;
        }
        let at = if borrowed.is_some() { tree.spans[e as usize] } else { c.at };
        if said.insert(at) {
            let what = if borrowed.is_some() { "a slice" } else { "an array" };
            cx.emit(&USELESS_VEC, at, "useless use of `vec!`", vec![(crate::NOWHERE, format!("help: you can use {what} directly"))]);
        }
    }
}

/// The expression with what the checker added around it.
fn adjusted(tree: &Tree, walk: &expr::Walk, mut x: Id) -> Id {
    while let Some(p) = walk.parent(x) {
        if !matches!(tree.exprs[p as usize].e, E::Ref(..) | E::Deref(_) | E::OverDeref(_) | E::Coerce(_) | E::Never(_)) {
            break;
        }
        x = p;
    }
    x
}

fn is_slice(cx: &Cx, tree: &Tree, x: Id) -> bool {
    matches!(cx.kind(tree.exprs[x as usize].ty), Kind::Ref(_, t) if matches!(cx.kind(t), Kind::Slice(_)))
}

/// `None` if a `Vec` is needed; else whether it is used as a slice, and the size that counts.
fn usage(cx: &mut Cx, tree: &Tree, walk: &expr::Walk, e: Id) -> Option<(bool, i128)> {
    let parent = walk.parent(e)?;
    match &tree.exprs[parent as usize].e {
        E::Block(stmts, _) => {
            for s in stmts {
                let Stmt::Let(p, Some(v), _) = *s else { continue };
                if v != e {
                    continue;
                }
                if tree.typed_lets.contains(&p) {
                    return None;
                }
                if let P::Bind(local, _, None) = tree.pats[p as usize].p {
                    let all = walk.order.iter().filter(|&&u| matches!(tree.exprs[u as usize].e, E::Local(l) if l == local)).all(|&u| {
                        let top = adjusted(tree, walk, u);
                        is_slice(cx, tree, top) || walk.parent(top).is_some_and(|q| expr::node(cx, tree, q) == K::Index
                            || matches!(tree.exprs[q as usize].e, E::Call(f, ref args) if args.len() == 1 && cx.called(tree, f).is_some_and(|d| matches!(cx.name(d), "len" | "is_empty" | "as_ptr"))))
                    });
                    return all.then_some((false, 24));
                }
                return None;
            }
        }
        E::Call(..) => {
            let around = walk.parent(parent);
            if around.is_some_and(|f| matches!(tree.exprs[f as usize].e, E::For(_, _, i, _, _) if expr::for_over(cx, tree, i) == e)) {
                return cx.msrv_is(1, 53).then_some((false, 24));
            }
        }
        E::For(_, _, i, _, _) if expr::for_over(cx, tree, *i) == e => return cx.msrv_is(1, 53).then_some((false, 24)),
        _ => {}
    }
    let top = adjusted(tree, walk, e);
    is_slice(cx, tree, top).then_some((true, 16))
}
