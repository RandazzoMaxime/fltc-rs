//! More of `m_more`.


use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, P, Tree};
use ftl_types::ty::Kind;

use crate::rules::mutil::*;
use crate::{Cx, MethodOf, NOWHERE};
use crate::rules::m_more::*;
use crate::rules::m_more_b::*;

pub(super) fn filter_then_map(cx: &mut Cx, tree: &Tree, m: &Mcall) {
    let Some(first) = mcall(cx, tree, m.recv) else { return };
    let find = match first.name {
        "filter" => false,
        "find" => true,
        _ => return,
    };
    if !first.std || first.args.len() != 1 || !(first.of == "Iterator" || first.of == "Option" && !find) {
        return;
    }
    let at = first.name_at;
    let test = method_of_arg(cx, tree, first.args[0]);
    let then = method_of_arg(cx, tree, m.args[0]);
    if !find && then == Some("unwrap") {
        match test {
            Some("is_some") => return cx.emit(&OPTION_FILTER, at, "`filter` for `Some` followed by `unwrap`", help("consider using `flatten` instead")),
            Some("is_ok") => return cx.emit(&RESULT_FILTER, at, "`filter` for `Ok` followed by `unwrap`", help("consider using `flatten` instead")),
            _ => {}
        }
    }
    // `filter(|x| x.f().is_some()).map(|x| x.f().unwrap())`.
    let Some((p1, b1)) = closure(cx, tree, first.args[0]) else { return };
    let Some((p2, b2)) = closure(cx, tree, m.args[0]) else { return };
    let ([p1], [p2]) = (&p1[..], &p2[..]) else { return };
    let under = match tree.pats[*p1 as usize].p {
        P::Deref(q) => q,
        _ => *p1,
    };
    let (Some(l1), Some(l2)) = (pat_local(tree, under), pat_local(tree, *p2)) else { return };
    let Some(check) = mcall_any(cx, tree, peel_block(tree, b1)) else { return };
    let kind = match (check.of, check.name) {
        ("Option", "is_some") => "Option",
        ("Result", "is_ok") => "Result",
        _ => return,
    };
    let Some(got) = mcall_any(cx, tree, peel_block(tree, b2)) else { return };
    if !got.std || got.of != kind || !matches!(got.name, "unwrap" | "expect" | "unwrap_or") {
        return;
    }
    let mut value = got.recv;
    if let Some(c) = mcall_any(cx, tree, value)
        && c.args.is_empty()
        && matches!(c.name, "clone" | "as_ref" | "copied" | "cloned" | "as_deref" | "as_mut" | "as_deref_mut" | "to_owned")
    {
        value = c.recv;
    }
    if !same_but(cx, tree, check.recv, l1, value, l2, true) {
        return;
    }
    let (lint, name) = if find { (&FIND_MAP, "find") } else { (&FILTER_MAP, "filter") };
    cx.emit(lint, at, format!("`{name}(..).map(..)` can be simplified as `{name}_map(..)`"), help("try"));
}

/// Whether two expressions are the same, where the one uses `l1` for what the other calls `l2`.
pub(super) fn same_but(cx: &mut Cx, tree: &Tree, a: Id, l1: u32, b: Id, l2: u32, top: bool) -> bool {
    let typed = ty(tree, a) == ty(tree, b);
    let bare = |mut x: Id| {
        while let E::Ref(_, y) | E::Deref(y) | E::OverDeref(y) | E::Coerce(y) = tree.exprs[x as usize].e {
            x = y;
        }
        x
    };
    let (a, b) = (bare(a), bare(b));
    match (&tree.exprs[a as usize].e, &tree.exprs[b as usize].e) {
        (E::Local(x), E::Local(y)) => *x == l1 && *y == l2 && (top || typed) || x == y && *x != l1,
        (&E::Field(x, i), &E::Field(y, j)) => i == j && same_but(cx, tree, x, l1, y, l2, top),
        (&E::Call(..), &E::Call(..)) if mcall_any(cx, tree, a).is_none() => {
            let (Some((f, x)), Some((g, y))) = (path_call(cx, tree, a), path_call(cx, tree, b)) else { return false };
            let (x, y) = (x.to_vec(), y.to_vec());
            f == g && x.len() == y.len() && x.iter().zip(&y).all(|(&x, &y)| same_but(cx, tree, x, l1, y, l2, false))
        }
        _ => {
            let (Some(c), Some(d)) = (mcall_any(cx, tree, a), mcall_any(cx, tree, b)) else { return same(cx, tree, a, b) };
            c.d == d.d && c.args.len() == d.args.len() && same_but(cx, tree, c.recv, l1, d.recv, l2, top) && c.args.iter().zip(&d.args).all(|(&x, &y)| same_but(cx, tree, x, l1, y, l2, false))
        }
    }
}

pub(super) fn path_ends_with(cx: &mut Cx, tree: &Tree, m: &Mcall) {
    let Some(s) = lit_str(tree, m.args[0]) else { return };
    let Some(ext) = s.strip_prefix(b".") else { return };
    if !(1..=3).contains(&ext.len()) || !ext.iter().all(|c| c.is_ascii_alphanumeric()) || [&b"git"[..], b"env"].contains(&ext) {
        return;
    }
    cx.emit(&PATH_EXT, m.at, "this looks like a failed attempt at checking for the file extension", help("try"));
}

/// `str::from_utf8(&s.as_bytes()[a..b])`.
pub(super) fn from_utf8(cx: &mut Cx, tree: &Tree, k: Id) {
    let Some((d, args)) = path_call(cx, tree, k) else { return };
    let [arg] = *args else { return };
    if std_name(cx, d) != "from_utf8" || macro_written(cx, tree.spans[k as usize]) {
        return;
    }
    let E::Ref(false, mut inner) = tree.exprs[arg as usize].e else { return };
    while let E::Coerce(y) | E::OverDeref(y) = tree.exprs[inner as usize].e {
        inner = y;
    }
    let (E::OverIndex(left, range) | E::Index(left, range)) = tree.exprs[inner as usize].e else { return };
    let left = strip(tree, left);
    let Some(c) = mcall_any(cx, tree, left) else { return };
    let ranged = matches!(cx.kind(ty(tree, range)), Kind::Adt(d, _) if cx.name(d) == "Range");
    if ranged && c.name == "as_bytes" && c.std && matches!(c.of, "str" | "String") {
        let at = tree.spans[k as usize];
        cx.emit(&FROM_UTF8, at, "calling a slice of `as_bytes()` with `from_utf8` should be not necessary", help("try"));
    }
}

pub(super) fn type_id_on_box(cx: &mut Cx, tree: &Tree, m: &Mcall) {
    let Kind::Ref(_, t) = cx.kind(ty(tree, m.recv_raw)) else { return };
    let Kind::Adt(_, args) = cx.kind(t) else { return };
    if std_adt(cx, t) != "Box" || !cx.low.c.t.get(args).first().is_some_and(|&u| matches!(cx.kind(u), Kind::Dyn(..))) {
        return;
    }
    let shown = cx.low.c.show(t);
    let notes = vec![
        (NOWHERE, "note: this returns the type id of the literal type `Box<_>` instead of the type id of the boxed value, which is most likely not what you want".into()),
        (NOWHERE, format!("note: if this is intentional, use `TypeId::of::<{shown}>()` instead, which makes it more clear")),
    ];
    cx.emit(&TYPE_ID, m.name_at, format!("calling `.type_id()` on `{shown}`"), notes);
}

/// `filter_map(|x| c.then(|| y))`.
pub(super) fn bool_then(cx: &mut Cx, tree: &Tree, m: &Mcall) {
    let Some((pats, body)) = closure(cx, tree, m.args[0]) else { return };
    let [p] = pats[..] else { return };
    let Some(t) = tree.pats.get(p as usize).map(|p| p.ty) else { return };
    if !is_copy(cx, t) {
        return;
    }
    let Some(c) = mcall(cx, tree, peel_block(tree, body)) else { return };
    let then = c.std && c.name == "then" && c.of == "bool" && c.args.len() == 1;
    if then && closure(cx, tree, c.args[0]).is_some() {
        cx.emit(&BOOL_THEN, m.name_at, "usage of `bool::then` in `filter_map`", help("use `filter` then `map` instead"));
    }
}

/// `a.and_then(|a| b.map(|b| (a, b)))`.
pub(super) fn option_zip(cx: &mut Cx, tree: &Tree, m: &Mcall) {
    let Some((pats, body)) = closure(cx, tree, m.args[0]) else { return };
    let [p] = pats[..] else { return };
    let Some(outer) = pat_local(tree, p) else { return };
    let Some(c) = mcall(cx, tree, peel_block(tree, body)) else { return };
    if c.of != "Option" || c.name != "map" || !c.std || c.args.len() != 1 || !msrv(cx, 1, 46) {
        return;
    }
    let Some((pats, inner_body)) = closure(cx, tree, c.args[0]) else { return };
    let [q] = pats[..] else { return };
    let Some(inner) = pat_local(tree, q) else { return };
    let E::Tuple(ref parts) = tree.exprs[peel_block(tree, inner_body) as usize].e else { return };
    let [a, b] = parts[..] else { return };
    let is = |x: Id, l: u32| matches!(tree.exprs[x as usize].e, E::Local(n) if n == l);
    let both = is(a, outer) && is(b, inner) || is(a, inner) && is(b, outer);
    let cheap = matches!(tree.exprs[strip(tree, c.recv) as usize].e, E::Local(_) | E::Field(..) | E::Static(..));
    if both && cheap && !uses_local(cx, tree, c.recv, outer) {
        cx.emit(&OPTION_ZIP, m.at, "manual implementation of `Option::zip`", help("use `zip`"));
    }
}

pub(super) fn out_of_bounds(cx: &mut Cx, tree: &Tree, m: &Mcall) {
    let n = or_init(cx, tree, m.args[0]);
    let Some(n) = lit_int(tree, n) else { return };
    let called = node_kind(cx, tree.spans[m.recv as usize]) == K::Call;
    let len = if called && let Some((d, args)) = path_call(cx, tree, m.recv) {
        match (std_name(cx, d), args.len()) {
            ("once", 1) => 1,
            ("empty", 0) => 0,
            _ => return,
        }
    } else {
        let Some(iter) = mcall_any(cx, tree, m.recv) else { return };
        if !matches!(iter.name, "iter" | "iter_mut" | "into_iter") || !iter.args.is_empty() {
            return;
        }
        let t = cx.peel(ty(tree, iter.recv));
        let shown = cx.low.c.show(t);
        match shown.strip_prefix('[').and_then(|s| s.rsplit_once("; ")?.1.strip_suffix(']')?.parse().ok()) {
            Some(len) => len,
            None => return,
        }
    };
    if n > len {
        let (msg, note) = if m.name == "skip" {
            ("this `.skip()` call skips more items than the iterator will produce", "this operation is useless and will create an empty iterator")
        } else {
            ("this `.take()` call takes more items than the iterator will produce", "this operation is useless and the returned iterator will simply yield the same items")
        };
        cx.emit(&BOUNDS, m.at, msg, vec![(NOWHERE, format!("note: {note}"))]);
    }
}

pub(super) fn last(cx: &mut Cx, tree: &Tree, m: &Mcall) {
    let t = ty(tree, m.recv);
    let t = match cx.kind(t) {
        Kind::Ref(_, u) => u,
        _ => t,
    };
    if !implements(cx, t, &["core", "double_ended", "DoubleEndedIterator"]) {
        return;
    }
    // Where `last` is its own, and where the iterator only borrows what it may change, the rest is run.
    if let Kind::Adt(_, args) = cx.kind(t)
        && cx.low.c.t.get(args).iter().any(|&u| matches!(cx.kind(u), Kind::Ref(true, _)))
    {
        return;
    }
    // A type may have a `last` of its own, as `Chars` has.
    if let Kind::Adt(adt, _) = cx.kind(t)
        && (1..cx.low.c.r.defs.len() as u32).any(|d| {
            let def = cx.def(d);
            def.kind == K::Fn && cx.name(d) == "last" && matches!(cx.def(def.parent).kind, K::Impl) && matches!(cx.method_of(d), Some(MethodOf::Trait("Iterator", _))) && {
                let this = cx.low.c.implementation(def.parent).this;
                matches!(cx.kind(this), Kind::Adt(o, _) if o == adt)
            }
        })
    {
        return;
    }
    let msg = "called `Iterator::last` on a `DoubleEndedIterator`; this will needlessly iterate the entire iterator";
    cx.emit(&LAST, m.at, msg, help("try `next_back()`"));
}

pub static RULES: &[crate::Rule] = &[];
