//! Iterators: copies made before they are needed, and ranges that say less than they could.

use ftl_types::tree::{E, Id, P, Tree};

use crate::rules::mutil::*;
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static EAGER: Lint = lint("clippy::iter_overeager_cloned", Group::Perf);
static WITH_DRAIN: Lint = lint("clippy::iter_with_drain", Group::Nursery);
static CLEAR_DRAIN: Lint = lint("clippy::clear_with_drain", Group::Nursery);
static UNUSED_ARG: Lint = lint("clippy::map_with_unused_argument_over_ranges", Group::Restriction);
static PEEK: Lint = lint("clippy::by_ref_peekable_peek", Group::Suspicious);

pub static RULES: &[Rule] = &[Rule { lints: &[&EAGER, &WITH_DRAIN, &CLEAR_DRAIN, &UNUSED_ARG, &PEEK], pass: Pass::Body(lazy) }];

fn help(text: &str) -> Vec<((u32, u32), String)> {
    vec![(NOWHERE, format!("help: {text}"))]
}

fn lazy(cx: &mut Cx, tree: &Tree) {
    for k in 0..tree.exprs.len() as Id {
        let Some(m) = mcall(cx, tree, k) else { continue };
        if !m.std {
            continue;
        }
        match (m.of, m.name, m.args.len()) {
            ("Iterator", "count" | "last" | "next" | "flatten", 0) | ("Iterator", "nth" | "skip" | "take" | "filter" | "find", 1) => {
                eager(cx, tree, &m);
            }
            ("Vec" | "VecDeque", "drain", 1) => drain_all(cx, tree, &m),
            ("String" | "HashMap" | "HashSet" | "BinaryHeap", "drain", _) => drain_clears(cx, tree, &m),
            ("Iterator", "map", 1) => unused_arg(cx, tree, &m),
            ("Peekable", "peek", 0) => peek(cx, tree, &m),
            _ => {}
        }
    }
}

/// `v.iter().cloned().next()`, where `next().cloned()` copies one element only.
fn eager<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let Some(cloned) = inner(cx, tree, m) else { return };
    if cloned.name != "cloned" || cloned.of != "Iterator" || !cloned.std {
        return;
    }
    // What is not `Copy` is what costs.
    let Some(t) = crate::rules::m_strict_b::yields(cx, tree, cloned.recv, 0) else { return };
    let ftl_types::ty::Kind::Ref(_, item) = cx.kind(t) else { return };
    if is_copy(cx, item) || m.name == "count" || m.name == "flatten" && !matches!(std_adt(cx, item), "Vec" | "Option") {
        return;
    }
    if matches!(m.name, "filter" | "find") {
        // A test that changes something would see other values.
        if closure(cx, tree, m.args[0]).is_none_or(|(_, b)| !pure(cx, tree, b) && mcall_any(cx, tree, peel_block(tree, b)).is_none()) {
            return;
        }
    }
    cx.emit(&EAGER, m.at, "unnecessarily eager cloning of iterator items", help("try"));
}

/// Whether a range is `..`, `0..`, or ends at the length of the collection.
fn whole(cx: &mut Cx, tree: &Tree, range: Id, of: Id) -> bool {
    let E::Adt(d, ref fields, _) = tree.exprs[range as usize].e else {
        // `..` is a value without fields.
        return std_adt(cx, ty(tree, range)) == "RangeFull";
    };
    let name = cx.name(d);
    if name == "RangeFull" {
        return true;
    }
    if !matches!(name, "Range" | "RangeFrom" | "RangeTo") {
        return false;
    }
    let same_local = |x: Id| matches!((&tree.exprs[strip(tree, x) as usize].e, &tree.exprs[strip(tree, of) as usize].e), (E::Local(a), E::Local(b)) if a == b);
    let mut fields = fields.iter().map(|f| f.1).collect::<Vec<_>>().into_iter();
    let (start, end) = match name {
        "Range" => (fields.next(), fields.next()),
        "RangeFrom" => (fields.next(), None),
        _ => (None, fields.next()),
    };
    start.is_none_or(|s| lit_int(tree, s) == Some(0))
        && end.is_none_or(|e| mcall_any(cx, tree, e).is_some_and(|c| c.name == "len" && c.args.is_empty() && same_local(c.recv)))
}

fn drain_all<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let borrowed = matches!(cx.kind(ty(tree, m.recv)), ftl_types::ty::Kind::Ref(..));
    if !whole(cx, tree, m.args[0], m.recv) {
        return;
    }
    let t = ty(tree, m.recv);
    let t = cx.peel(t);
    let name = std_adt(cx, t);
    // `v.drain(..);` alone only empties it.
    let dropped = tree.exprs.iter().any(|x| {
        matches!(x.e, E::Block(ref stmts, _) if stmts.iter().any(|s| matches!(*s, ftl_types::tree::Stmt::Expr(v) if v == m.k)))
    });
    if dropped {
        cx.emit(&CLEAR_DRAIN, m.name_at, format!("`drain` used to clear a `{name}`"), help("try `clear()`"));
    } else if !borrowed && !matches!(tree.exprs[strip(tree, m.recv) as usize].e, E::Field(..)) {
        cx.emit(&WITH_DRAIN, m.name_at, format!("`drain(..)` used on a `{name}`"), help("try `into_iter()`"));
    }
}

fn drain_clears<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let t = ty(tree, m.recv);
    let t = cx.peel(t);
    let name = std_adt(cx, t);
    let all = match m.args.first() {
        None => true,
        Some(&range) => name == "String" && whole(cx, tree, range, m.recv),
    };
    let dropped = tree.exprs.iter().any(|x| {
        matches!(x.e, E::Block(ref stmts, _) if stmts.iter().any(|s| matches!(*s, ftl_types::tree::Stmt::Expr(v) if v == m.k)))
    });
    if all && dropped {
        cx.emit(&CLEAR_DRAIN, m.name_at, format!("`drain` used to clear a `{name}`"), help("try `clear()`"));
    }
}

/// `(0..n).map(|_| x)`.
fn unused_arg<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    // `a..b` is built as a struct, `a..=b` by `RangeInclusive::new`.
    let range = std_adt(cx, tree.exprs[m.recv as usize].ty);
    let (start, end, inclusive) = match tree.exprs[m.recv as usize].e {
        E::Adt(_, ref fields, _) if range == "Range" && fields.len() == 2 => (fields[0].1, fields[1].1, false),
        E::Adt(_, ref fields, _) if range == "RangeInclusive" && fields.len() >= 2 => (fields[0].1, fields[1].1, true),
        E::Call(_, ref args) if range == "RangeInclusive" && args.len() == 2 => (args[0], args[1], true),
        _ => return,
    };
    // Only from a number that is written, and to one that can be counted.
    if lit_int(tree, start).is_none() || inclusive && lit_int(tree, end) == Some(u128::MAX) {
        return;
    }
    let Some((pats, body)) = closure(cx, tree, m.args[0]) else { return };
    let [p] = pats[..] else { return };
    let unused = match tree.pats[p as usize].p {
        P::Wild => true,
        P::Bind(l, _, None) => !uses_local(cx, tree, body, l),
        _ => false,
    };
    if unused && msrv(cx, 1, 28) {
        cx.emit(&UNUSED_ARG, m.at, "map of a closure that does not depend on its parameter over a range", help("remove the explicit range and use `repeat_with` and `take`"));
    }
}

fn peek<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let Some(peekable) = inner(cx, tree, m) else { return };
    if peekable.name != "peekable" || !peekable.std {
        return;
    }
    if inner(cx, tree, &peekable).is_some_and(|c| c.name == "by_ref" && c.std) {
        let msg = "calling `.by_ref().peekable().peek()` will advance the underlying iterator and consume its first output";
        cx.emit(&PEEK, m.at, msg, help("to peek the first item without advancing the underlying iterator, use `.clone().next().as_ref()`"));
    }
}
