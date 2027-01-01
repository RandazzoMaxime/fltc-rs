//! More of `m_app`.


use ftl_types::tree::{E, Id, P, Tree};
use ftl_types::ty::Kind;

use crate::rules::mutil::*;
use crate::Cx;
use crate::rules::mutil_b::*;
use crate::rules::m_app::*;
use crate::rules::m_app_b::*;

/// `checked_add(b).unwrap_or(u32::MAX)`, which is `saturating_add`.
pub(super) fn saturating<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>, default: Option<Id>) {
    let Some(arith) = inner(cx, tree, m) else { return };
    let op = match arith.name {
        "checked_add" => "add",
        "checked_sub" => "sub",
        "checked_mul" => "mul",
        _ => return,
    };
    if !arith.std || arith.args.len() != 1 || !is_int(cx, ty(tree, arith.recv)) {
        return;
    }
    let signed = matches!(cx.kind(ty(tree, arith.recv)), Kind::Prim(p) if ftl_resolve::PRIMITIVES[p as usize].starts_with('i'));
    let max = match default {
        Some(d) => match extreme(cx, tree, d) {
            Some(m) => m,
            None => return,
        },
        // `0` is the smallest of an unsigned one.
        None if !signed && op == "sub" => false,
        None => return,
    };
    if signed {
        let arg = arith.args[0];
        let positive = match tree.exprs[arg as usize].e {
            E::Int(_) => true,
            E::Neg(y) if matches!(tree.exprs[y as usize].e, E::Int(_)) => false,
            _ => return,
        };
        if !matches!((op, positive, max), ("add", true, true) | ("add", false, false) | ("sub", false, true) | ("sub", true, false)) {
            return;
        }
    } else if !matches!((max, op), (true, "add" | "mul") | (false, "sub")) {
        return;
    }
    cx.emit(&SATURATING, m.at, "manual saturating arithmetic", vec![(crate::NOWHERE, format!("help: consider using `saturating_{op}`"))]);
}

pub(super) fn repeat_n<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let Some((d, args)) = path_call(cx, tree, m.recv) else { return };
    if args.len() != 1 || std_name(cx, d) != "repeat" || !matches!(cx.name(cx.parent(d)), "sources" | "repeat") || !msrv(cx, 1, 82) {
        return;
    }
    // Not where the type of the iterator has to stay the one of `Take<Repeat<_>>`.
    let unified = tree.exprs.iter().any(|x| match x.e {
        E::If(_, a, Some(b)) => a == m.k || b == m.k,
        E::Match(_, ref arms) => arms.iter().any(|arm| arm.2 == m.k),
        E::Array(ref l) => l.contains(&m.k),
        _ => false,
    });
    if !unified {
        cx.emit(&REPEAT_N, m.at, "this `repeat().take()` can be written more concisely", vec![(crate::NOWHERE, "help: consider using `repeat_n()` instead".into())]);
    }
}

/// `opt.iter().fold(init, f)`, which is `opt.as_ref().map_or(init, ..)`.
pub(super) fn over_option<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) -> bool {
    let (init, acc) = (m.args[0], m.args[1]);
    if !matches!(tree.exprs[init as usize].e, E::Int(_) | E::Str(_) | E::Local(_)) && lit_bool(tree, init).is_none() || !is_copy(cx, ty(tree, init)) {
        return false;
    }
    let Some(iter) = mcall(cx, tree, m.recv) else { return false };
    if !matches!(iter.name, "iter" | "iter_mut" | "into_iter") || !iter.args.is_empty() {
        return false;
    }
    let of = ty(tree, iter.recv);
    let of = cx.peel(of);
    let Some((pats, _)) = closure(cx, tree, acc) else { return false };
    if std_adt(cx, of) != "Option" || pats.len() != 2 || !matches!(tree.pats[pats[0] as usize].p, P::Wild | P::Bind(_, ftl_types::tree::By::Value, None)) {
        return false;
    }
    // Not a `mut` accumulator, nor an initial value that another closure is given.
    let (a, node) = tree.pat_spans[pats[0] as usize];
    let tok = cx.ast(a).nodes[node as usize].tok;
    if cx.text_or(a, tok) == "mut" || cx.text_or(a, tok.saturating_sub(1)) == "mut" {
        return false;
    }
    if let E::Local(l) = tree.exprs[init as usize].e {
        let given = tree.exprs.iter().any(|x| {
            matches!(x.e, E::Closure(n) if cx.low.c.closures[n as usize].pats.iter().any(|&p| pat_local(tree, p) == Some(l)))
        });
        if given {
            return false;
        }
    }
    let msg = "this `.fold` can be written more succinctly using another method";
    cx.emit(&FOLD, m.name_at, msg, vec![(crate::NOWHERE, "help: try `map_or`".into())]);
    true
}

pub static RULES: &[crate::Rule] = &[];
