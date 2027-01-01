//! More of `m_app`.


use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, P, Pid, Tree};
use ftl_types::ty::{BOOL, Kind};

use crate::rules::methods::cheap;
use crate::rules::mutil::*;
use crate::Cx;
use crate::rules::m_app::*;

pub(super) fn sort_by<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let Some((pats, body)) = closure(cx, tree, m.args[0]) else { return };
    let [l, r] = pats[..] else { return };
    let (mut left, mut right) = (vec![], vec![]);
    if !names(cx, tree, l, &mut left) || !names(cx, tree, r, &mut right) || left.len() != right.len() {
        return;
    }
    let Some(cmp) = mcall(cx, tree, body) else { return };
    if !cmp.is("Ord", "cmp") || cmp.args.len() != 1 {
        return;
    }
    let trim = |s: &'a str| s.trim_start_matches('&');
    let x = trim(text(cx, tree, cmp.recv));
    let y = trim(text(cx, tree, cmp.args[0]));
    let mirrored = |first: &[(String, Pid)], second: &[(String, Pid)]| {
        let (a, b) = (numbered(x, first, '\u{1}'), numbered(y, second, '\u{1}'));
        // Nothing of the other parameter may be left.
        a == b && numbered(x, second, '\u{2}') == x && numbered(y, first, '\u{2}') == y
    };
    let (reverse, key) = if mirrored(&left, &right) {
        (false, cmp.recv)
    } else if mirrored(&right, &left) {
        (true, cmp.recv)
    } else {
        return;
    };
    let unstable = m.name == "sort_unstable_by";
    let emit = |cx: &mut Cx, method: &str| {
        cx.emit(&SORT_BY, m.at, format!("consider using `{method}`"), vec![(crate::NOWHERE, "help: try".into())]);
    };
    let by_key = if unstable { "sort_unstable_by_key" } else { "sort_by_key" };
    let ord = ["core", "cmp", "Ord"];
    let mut t = ty(tree, key);
    if let E::Local(local) = tree.exprs[key as usize].e {
        if !reverse && pat_local(tree, l) == Some(local) && implements(cx, t, &ord) {
            return emit(cx, if unstable { "sort_unstable" } else { "sort" });
        }
        // `|a, b| b.cmp(a)`: the element, not the reference to it.
        if let Kind::Ref(_, u) = cx.kind(t) {
            t = u;
        }
        if !reverse && is_copy(cx, t) {
            return emit(cx, by_key);
        }
    }
    // Lifetimes are not in our types: a struct with one may borrow.
    let t = ty(tree, key);
    if let Kind::Adt(d, _) = cx.kind(t) {
        let def = cx.def(d);
        let head = crate::syntax::snippet(cx.low.c.r.s, def.ast, def.node);
        if head.split(['{', '(', ';']).next().unwrap_or("").contains('\'') {
            return;
        }
    }
    let field = matches!(tree.exprs[key as usize].e, E::Field(..));
    if !borrows(cx, t) && (!field || is_copy(cx, t)) {
        emit(cx, by_key);
    }
}

/// Whether a key of this type borrows from the element.
pub(super) fn borrows(cx: &Cx, t: ftl_types::ty::Ty) -> bool {
    match cx.kind(t) {
        Kind::Ref(..) => true,
        Kind::Tuple(l) | Kind::Adt(_, l) => cx.low.c.t.get(l).iter().any(|&u| borrows(cx, u)),
        _ => false,
    }
}

pub(super) fn fold<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let (init, acc) = (m.args[0], m.args[1]);
    if crate::rules::m_app_c::over_option(cx, tree, m) {
        return;
    }
    let (method, op, takes) = match (lit_bool(tree, init), lit_int(tree, init)) {
        (Some(false), _) => ("any", K::LogicOr, true),
        (Some(true), _) => ("all", K::And, true),
        (_, Some(0)) => ("sum", K::Add, false),
        (_, Some(1)) => ("product", K::Mul, false),
        _ => return,
    };
    let emit = |cx: &mut Cx| {
        let msg = "this `.fold` can be written more succinctly using another method";
        cx.emit(&FOLD, m.name_at, msg, vec![(crate::NOWHERE, format!("help: try `{method}`"))]);
    };
    // `fold(0, Add::add)`.
    let f = strip(tree, acc);
    if let (E::Fn, Kind::FnDef(d, _)) = (&tree.exprs[f as usize].e, cx.kind(ty(tree, f))) {
        let name = std_name(cx, d);
        if !takes && (name == "add" && op == K::Add || name == "mul" && op == K::Mul) {
            emit(cx);
        }
        return;
    }
    let Some((pats, body)) = closure(cx, tree, acc) else { return };
    let [a, b] = pats[..] else { return };
    let under = |p: Pid| match tree.pats[p as usize].p {
        P::Deref(q) => q,
        _ => p,
    };
    let (Some(a), Some(b)) = (pat_local(tree, under(a)), pat_local(tree, under(b))) else { return };
    let (x, y) = match tree.exprs[body as usize].e {
        E::Bin(o, x, y) if o == op => (x, y),
        E::And(x, y) if op == K::And => (x, y),
        E::Or(x, y) if op == K::LogicOr => (x, y),
        E::Call(f, ref args) if args.len() == 2 && !takes => {
            let written = node_kind(cx, tree.spans[body as usize]);
            if cx.called(tree, f).is_none() || written != op {
                return;
            }
            (args[0], args[1])
        }
        _ => return,
    };
    let is = |x: Id, l: u32| matches!(tree.exprs[strip(tree, x) as usize].e, E::Local(m) if m == l);
    let fits = is(x, a) && (takes || is(y, b)) || is(y, a) && (takes || is(x, b));
    if fits && (takes || is(x, a) || is(y, a)) && (ty(tree, body) == BOOL) == takes {
        emit(cx);
    }
}

pub(super) fn contains<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let Some(iter) = inner(cx, tree, m) else { return };
    if iter.name != "iter" || !iter.args.is_empty() {
        return;
    }
    // A slice, after the steps that `iter` takes.
    let t = cx.peel(ty(tree, iter.recv));
    let item = match cx.kind(t) {
        Kind::Slice(u) | Kind::Array(u, _) => u,
        _ if std_adt(cx, t) == "Vec" => match adt_args(cx, t).first() {
            Some(&u) => u,
            None => return,
        },
        _ => return,
    };
    let Some((pats, body)) = closure(cx, tree, m.args[0]) else { return };
    let [p] = pats[..] else { return };
    let p = match tree.pats[p as usize].p {
        P::Deref(q) => q,
        _ => p,
    };
    let Some(l) = pat_local(tree, p) else { return };
    let (x, y) = match tree.exprs[body as usize].e {
        E::Bin(K::Eq, x, y) => (x, y),
        E::Call(_, ref args) if args.len() == 2 && node_kind(cx, tree.spans[body as usize]) == K::Eq => {
            let unref = |x: Id| match tree.exprs[x as usize].e {
                E::Ref(false, y) => y,
                _ => x,
            };
            (unref(args[0]), unref(args[1]))
        }
        _ => return,
    };
    let is_param = |x: Id| match tree.exprs[x as usize].e {
        E::Local(n) => n == l,
        E::Deref(y) => matches!(tree.exprs[y as usize].e, E::Local(n) if n == l),
        _ => false,
    };
    let other = match (is_param(x), is_param(y)) {
        (true, false) => y,
        (false, true) => x,
        _ => return,
    };
    let value = match tree.exprs[other as usize].e {
        E::Deref(z) if matches!(tree.exprs[z as usize].e, E::Local(_)) => ty(tree, other),
        _ => ty(tree, other),
    };
    if value != item || uses_local(cx, tree, other, l) || !cheap(cx, tree, other) {
        return;
    }
    cx.emit(&CONTAINS, m.at, "using `contains()` instead of `iter().any()` is more efficient", vec![]);
}

/// Whether a value is the largest or smallest of its type: true for the largest.
pub(super) fn extreme(cx: &mut Cx, tree: &Tree, x: Id) -> Option<bool> {
    let t = ty(tree, x);
    let Kind::Prim(p) = cx.kind(t) else { return None };
    let name = ftl_resolve::PRIMITIVES[p as usize];
    let signed = name.starts_with('i');
    let bits: u32 = match name.get(1..)? {
        "8" => 8,
        "16" => 16,
        "32" => 32,
        "64" => 64,
        "128" => 128,
        "size" => 64,
        _ => return None,
    };
    let max: u128 = if signed { (1 << (bits - 1)) - 1 } else if bits == 128 { u128::MAX } else { (1 << bits) - 1 };
    match tree.exprs[x as usize].e {
        E::Const(d, _) if !std_name(cx, d).is_empty() => match cx.name(d) {
            "MAX" => Some(true),
            "MIN" => Some(false),
            _ => None,
        },
        E::Call(f, ref args) if args.is_empty() => match std_name(cx, cx.called(tree, f)?) {
            "max_value" => Some(true),
            "min_value" => Some(false),
            _ => None,
        },
        E::Neg(y) => (signed && lit_int(tree, y) == Some(max + 1)).then_some(false),
        _ => {
            let v = lit_int(tree, x)?;
            if v == max {
                Some(true)
            } else {
                (!signed && v == 0).then_some(false)
            }
        }
    }
}

pub static RULES: &[crate::Rule] = &[];
