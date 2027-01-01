//! Ranges: a test of both ends that `contains` says, and ranges that are empty.

use std::cmp::Ordering;

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};

use crate::expr::{self, Value, ty, written};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static CONTAINS: Lint = lint("clippy::manual_range_contains", Group::Style);
static EMPTY: Lint = lint("clippy::reversed_empty_ranges", Group::Correctness);

pub static RULES: &[Rule] = &[Rule { lints: &[&CONTAINS, &EMPTY], pass: Pass::Body(ranges) }];

fn ranges(cx: &mut Cx, tree: &Tree) {
    let walk = expr::walk(cx, tree);
    for &k in &walk.order {
        if let Some((op @ (K::And | K::BitAnd | K::LogicOr | K::BitOr), a, b)) = expr::binary(cx, tree, k)
            && written(cx, tree, k)
            && !expr::in_const(cx)
            && cx.msrv_is(1, 35)
        {
            contains(cx, tree, k, op, a, b);
        }
        let kind = expr::node(cx, tree, k);
        if matches!(kind, K::Range | K::RangeInclusive) && written(cx, tree, k) {
            empty(cx, tree, &walk, k, kind);
        }
    }
}

/// One comparison of a local with a constant.
struct Bound {
    local: u32,
    value: Value,
    name: Id,
    bound: Id,
    /// The side of the constant on which the local is.
    side: Ordering,
    inclusive: bool,
}

fn bound(cx: &mut Cx, tree: &Tree, x: Id) -> Option<Bound> {
    let (op, l, r) = expr::binary(cx, tree, x)?;
    let (inclusive, side) = match op {
        K::Gt => (false, Ordering::Greater),
        K::Ge => (true, Ordering::Greater),
        K::Lt => (false, Ordering::Less),
        K::Le => (true, Ordering::Less),
        _ => return None,
    };
    let (l, r) = (expr::unadjusted(tree, l), expr::unadjusted(tree, r));
    let local = |x: Id| match tree.exprs[x as usize].e {
        E::Local(l) if expr::node(cx, tree, x) == K::Path => Some(l),
        _ => None,
    };
    let (mut ll, mut rl) = (local(l), local(r));
    // As written: `*x` is not the name.
    let (a, n) = expr::at(tree, x);
    let written = cx.ast(a).nodes[n as usize];
    if written.b != 0 {
        ll = ll.filter(|_| cx.ast(a).nodes[written.a as usize].kind == K::Path);
        rl = rl.filter(|_| cx.ast(a).nodes[written.b as usize].kind == K::Path);
    }
    if let Some(id) = ll {
        let value = expr::constant(cx, tree, r)?;
        Some(Bound { local: id, value, name: l, bound: r, side, inclusive })
    } else {
        let id = rl?;
        let value = expr::constant(cx, tree, l)?;
        Some(Bound { local: id, value, name: r, bound: l, side: side.reverse(), inclusive })
    }
}

fn contains(cx: &mut Cx, tree: &Tree, whole: Id, op: K, left: Id, right: Id) {
    let both = matches!(op, K::And | K::BitAnd);
    // In a chain, the last of those on the left is next to the right.
    let mut first = left;
    if let Some((o, _, b)) = expr::binary(cx, tree, left)
        && o == op
        && !(expr::snippet(cx, tree, left).ends_with(')') && !expr::snippet(cx, tree, b).ends_with(')'))
    {
        first = b;
    }
    let (Some(l), Some(r)) = (bound(cx, tree, first), bound(cx, tree, right)) else { return };
    if l.local != r.local || l.side == r.side {
        return;
    }
    let order = l.value.compared(r.value);
    let (lower, upper) = if both && order == Some(r.side) {
        let (lo, hi) = if r.side == Ordering::Less { (&l, &r) } else { (&r, &l) };
        if !lo.inclusive {
            return;
        }
        (lo, hi)
    } else if !both && order == Some(l.side) {
        // Not for floats, where NaN is outside both.
        if expr::is_float(cx, ty(tree, l.name)) {
            return;
        }
        let (lo, hi) = if l.side == Ordering::Less { (&l, &r) } else { (&r, &l) };
        if lo.inclusive {
            return;
        }
        (lo, hi)
    } else {
        return;
    };
    let inclusive = if both { upper.inclusive } else { !upper.inclusive };
    let (kind, dots) = if inclusive { ("RangeInclusive", "..=") } else { ("Range", "..") };
    let (name, lo, hi) = (expr::snippet(cx, tree, l.name), expr::snippet(cx, tree, lower.bound), expr::snippet(cx, tree, upper.bound));
    let space = if lo.ends_with('.') { " " } else { "" };
    let not = if both { "" } else { "!" };
    let help = format!("help: use: `{not}({lo}{space}{dots}{hi}).contains(&{name})`");
    let at = if first == left { expr::at(tree, whole) } else { expr::at(tree, first) };
    cx.emit(&CONTAINS, at, format!("manual `{not}{kind}::contains` implementation"), vec![(NOWHERE, help)]);
}

/// The two ends of a written range.
fn ends(tree: &Tree, k: Id) -> Option<(Id, Id)> {
    match tree.exprs[k as usize].e {
        // An inclusive one has a third field, which is not written.
        E::Adt(_, ref fields, _) if fields.len() >= 2 => Some((fields[0].1, fields[1].1)),
        E::Call(_, ref args) if args.len() == 2 => Some((args[0], args[1])),
        _ => None,
    }
}

fn empty(cx: &mut Cx, tree: &Tree, walk: &expr::Walk, k: Id, kind: K) {
    let Some((start, end)) = ends(tree, k) else { return };
    if !expr::is_integer(cx, ty(tree, start)) {
        return;
    }
    let (Some(a), Some(b)) = (expr::constant(cx, tree, start), expr::constant(cx, tree, end)) else { return };
    let Some(order) = a.compared(b) else { return };
    let is_empty = if kind == K::Range { order != Ordering::Less } else { order == Ordering::Greater };
    if !is_empty {
        return;
    }
    let mut parent = walk.parent(k);
    while let Some(p) = parent
        && matches!(tree.exprs[p as usize].e, E::Coerce(_))
    {
        parent = walk.parent(p);
    }
    if parent.is_some_and(|p| matches!(tree.exprs[p as usize].e, E::Index(..) | E::OverIndex(..)) || matches!(expr::node(cx, tree, p), K::Index)) {
        // `n..n` as an index is of use.
        if order != Ordering::Equal {
            cx.emit(&EMPTY, expr::at(tree, k), "this range is reversed and using it to index a slice will panic at run-time", vec![]);
        }
        return;
    }
    let for_loop = |cx: &Cx| parent.is_some_and(|p| expr::node(cx, tree, p) == K::For || matches!(tree.exprs[p as usize].e, E::For(..)));
    if order == Ordering::Equal && !for_loop(cx) {
        return;
    }
    let mut notes = vec![];
    if order != Ordering::Equal {
        let dots = if kind == K::Range { ".." } else { "..=" };
        let (s, e) = (expr::snippet(cx, tree, start), expr::snippet(cx, tree, end));
        notes.push((NOWHERE, format!("help: consider using the following if you are attempting to iterate over this range in reverse: `({e}{dots}{s}).rev()`")));
    }
    cx.emit(&EMPTY, expr::at(tree, k), "this range is empty so it will yield no values", notes);
}
