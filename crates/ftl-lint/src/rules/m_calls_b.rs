//! More of `m_calls`.


use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Stmt, Tree};
use ftl_types::ty::Kind;

use crate::rules::mutil::*;
use crate::Cx;
use crate::rules::m_calls::*;

/// A line read from the input keeps its newline.
pub(super) fn read_line<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let mut buffer = m.args[0];
    while let E::Ref(_, y) | E::Deref(y) | E::OverDeref(y) = tree.exprs[buffer as usize].e {
        buffer = y;
    }
    let E::Local(l) = tree.exprs[buffer as usize].e else { return };
    let is = |mut x: Id| {
        while let E::Ref(_, y) | E::Deref(y) | E::OverDeref(y) | E::Coerce(y) = tree.exprs[x as usize].e {
            x = y;
        }
        matches!(tree.exprs[x as usize].e, E::Local(n) if n == l)
    };
    // The first use after the call.
    let here = cx.ast(m.at.0).nodes[m.at.1 as usize].tok;
    let use_after = (0..tree.exprs.len() as Id)
        .filter(|&x| matches!(tree.exprs[x as usize].e, E::Local(n) if n == l))
        .filter(|&x| {
            let (a, node) = tree.spans[x as usize];
            a == m.at.0 && cx.ast(a).nodes[node as usize].tok > here && x != buffer
        })
        .min_by_key(|&x| cx.ast(m.at.0).nodes[tree.spans[x as usize].1 as usize].tok);
    let Some(first) = use_after else { return };
    let literal = |x: Id| lit_str(tree, x).is_some_and(|s| !s.ends_with(b"\n"));
    for x in 0..tree.exprs.len() as Id {
        let at = tree.spans[x as usize];
        let mut found = None;
        if let Some(c) = mcall_any(cx, tree, x) {
            let mut r = c.recv;
            while let E::Deref(y) | E::OverDeref(y) = tree.exprs[r as usize].e {
                r = y;
            }
            if r != first && !(is(c.recv) && c.recv == first) {
                continue;
            }
            if c.name == "parse" && c.args.is_empty() {
                let ok = adt_args(cx, ty(tree, x)).first().copied();
                if ok.is_some_and(|t| matches!(cx.kind(t), Kind::Prim(p) if !matches!(ftl_resolve::PRIMITIVES[p as usize], "str" | "char"))) {
                    found = Some((c.name_at, "calling `.parse()` on a string without trimming the trailing newline character"));
                }
            } else if c.name == "ends_with" && c.args.first().is_some_and(|&a| literal(a)) {
                found = Some((at, "checking the end of a string without trimming the trailing newline character"));
            }
        } else {
            let sides = match tree.exprs[x as usize].e {
                E::Bin(K::Eq, a, b) => Some((a, b)),
                E::Call(_, ref args) if args.len() == 2 && node_kind(cx, at) == K::Eq => Some((args[0], args[1])),
                _ => None,
            };
            if let Some((a, b)) = sides {
                let bare = |mut x: Id| {
                    while let E::Ref(_, y) = tree.exprs[x as usize].e {
                        x = y;
                    }
                    x
                };
                let (a, b) = (bare(a), bare(b));
                if is(a) && literal(b) || is(b) && literal(a) {
                    found = Some((at, "comparing a string literal without trimming the trailing newline character"));
                }
            }
        }
        if let Some((at, msg)) = found {
            cx.emit(&READ_LINE, at, msg, help("try `.trim_end()`"));
            return;
        }
    }
}

/// `[a].iter()`, `None.iter()`.
pub(super) fn few<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let x = m.recv;
    let count = match tree.exprs[x as usize].e {
        E::Array(ref l) if l.len() < 2 => l.len(),
        _ => match ctor(cx, tree, x) {
            Some(("None", _)) => 0,
            Some(("Some", _)) => 1,
            _ => return,
        },
    };
    // Where the type of the iterator has to agree with another, it stays.
    let used = tree.exprs.iter().enumerate().any(|(n, e)| {
        mcall_target(tree, e, m.k) && node_kind(cx, tree.spans[n]) == K::Method
            || matches!(e.e, E::Block(ref stmts, _) if stmts.iter().any(|s| matches!(*s, Stmt::Expr(v) if v == m.k)))
    });
    if !used {
        return;
    }
    if count == 1 {
        cx.emit(&ONE_ITEM, m.at, format!("`{}` call on a collection with only one item", m.name), help("try `std::iter::once`"));
    } else {
        cx.emit(&NO_ITEM, m.at, format!("`{}` call on an empty collection", m.name), help("try `std::iter::empty()`"));
    }
}

/// Whether `k` is the receiver of a call.
pub(super) fn mcall_target(tree: &Tree, e: &ftl_types::tree::Expr, k: Id) -> bool {
    matches!(e.e, E::Call(_, ref args) if args.first().is_some_and(|&a| strip(tree, a) == k))
}

pub(super) fn try_fold<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let init = m.args[0];
    let wrapped = matches!(ctor(cx, tree, init), Some(("Some" | "Ok", _)));
    if wrapped && closure(cx, tree, m.args[1]).is_some() && msrv(cx, 1, 27) {
        let msg = "usage of `Iterator::fold` on a type that implements `Try`";
        cx.emit(&TRY_FOLD, after_receiver(cx, m.name_at), msg, help("use `try_fold` instead"));
    }
}

/// `s.replace('a', "x").replace('b', "x")`.
pub(super) fn replaces<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let chars = |cx: &mut Cx, x: Id| peeled(cx, ty(tree, x)) == "char";
    let Some(before) = inner(cx, tree, m) else { return };
    if before.name != "replace" || before.of != "str" || !chars(cx, m.args[0]) || !chars(cx, before.args[0]) || !same(cx, tree, m.args[1], before.args[1]) || !pure(cx, tree, m.args[1]) || !msrv(cx, 1, 58) {
        return;
    }
    // Once for a chain, at its first call.
    if inner(cx, tree, &before).is_some_and(|c| c.name == "replace" && chars(cx, c.args[0]) && same(cx, tree, c.args[1], before.args[1])) {
        return;
    }
    cx.emit(&REPLACE, before.name_at, "used consecutive `str::replace` call", help("replace with `replace([..], ..)`"));
}

pub(super) fn c_str<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let mut x = m.recv;
    while let E::Coerce(y) | E::Deref(y) = tree.exprs[x as usize].e {
        x = y;
    }
    let (a, node) = tree.spans[x as usize];
    let written = crate::syntax::snippet(cx.low.c.r.s, a, node);
    if written.starts_with("b\"") && written.ends_with("\\0\"") && !written[2..written.len() - 3].contains("\\0") && msrv(cx, 1, 77) {
        cx.emit(&C_STR, m.at, "manually constructing a nul-terminated string", help("use a `c\"\"` literal"));
    }
}

pub static RULES: &[crate::Rule] = &[];
