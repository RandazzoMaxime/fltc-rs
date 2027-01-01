//! Loops that a method of slices says, that wait without a hint, or whose range is changed in vain.

use ftl_syntax::Kind as K;
use ftl_types::infer::Tri;
use ftl_types::tree::{E, Id, P, Pid, Stmt, Tree};
use ftl_types::ty::Kind;

use crate::expr::{self, ty, written};
use crate::{Cx, Group, Lint, MethodOf, NOWHERE, Pass, Rule, lint};

static FILL: Lint = lint("clippy::manual_slice_fill", Group::Style);
static RANGE_BOUND: Lint = lint("clippy::mut_range_bound", Group::Suspicious);
static SPIN: Lint = lint("clippy::missing_spin_loop", Group::Style);
static INTO_ITER: Lint = lint("clippy::explicit_into_iter_loop", Group::Pedantic);

pub static RULES: &[Rule] = &[Rule { lints: &[&FILL, &RANGE_BOUND, &SPIN, &INTO_ITER], pass: Pass::Body(loops) }];

fn loops(cx: &mut Cx, tree: &Tree) {
    let walk = expr::walk(cx, tree);
    for &k in &walk.order {
        match tree.exprs[k as usize].e {
            E::For(_, pattern, it, _, body) => {
                let (a, node) = expr::at(tree, k);
                if written(cx, tree, k) && cx.ast(a).nodes[node as usize].kind == K::For && written(cx, tree, body) {
                    let over = expr::for_over(cx, tree, it);
                    fill(cx, tree, k, pattern, over, body);
                    range_bound(cx, tree, over, body);
                    into_iter(cx, tree, over);
                }
            }
            E::While(_, condition, body) => spin(cx, tree, condition, body),
            _ => {}
        }
    }
}

/// The one thing that a block does.
fn only(tree: &Tree, mut x: Id) -> Id {
    loop {
        x = match tree.exprs[x as usize].e {
            E::Block(ref stmts, Some(y)) if stmts.is_empty() => y,
            E::Block(ref stmts, None) if stmts.len() == 1 => match stmts[0] {
                Stmt::Expr(y) => y,
                _ => return x,
            },
            E::Coerce(y) => y,
            _ => return x,
        };
    }
}

fn local(tree: &Tree, x: Id) -> Option<u32> {
    match tree.exprs[expr::unadjusted(tree, x) as usize].e {
        E::Local(l) => Some(l),
        _ => None,
    }
}

/// The two ends of a `a..b`.
fn range(cx: &Cx, tree: &Tree, x: Id) -> Option<(Id, Id)> {
    if expr::node(cx, tree, x) != K::Range {
        return None;
    }
    match tree.exprs[x as usize].e {
        E::Adt(_, ref fields, _) if fields.len() >= 2 => Some((fields[0].1, fields[1].1)),
        _ => None,
    }
}

/// Whether the value is the same for each element: a constant or a name that the loop leaves.
fn steady(cx: &mut Cx, tree: &Tree, value: Id, not: u32) -> bool {
    let value = expr::unadjusted(tree, value);
    match tree.exprs[value as usize].e {
        E::Local(l) => l != not,
        E::Const(..) => true,
        _ => expr::node(cx, tree, value) == K::Literal,
    }
}

/// `for i in 0..v.len() { v[i] = x }` and `for slot in &mut v { *slot = x }`
fn fill(cx: &mut Cx, tree: &Tree, k: Id, pattern: Pid, over: Id, body: Id) {
    if !cx.msrv_is(1, 50) || expr::in_const(cx) {
        return;
    }
    let P::Bind(bound, ..) = tree.pats[pattern as usize].p else { return };
    let E::Assign(place, value) = tree.exprs[only(tree, body) as usize].e else { return };
    if !written(cx, tree, value) {
        return;
    }
    let clone = cx.low.c.lang.clone;
    let found = if let Some((start, end)) = range(cx, tree, over) {
        let E::Index(slice, index) = tree.exprs[place as usize].e else { return };
        let E::Call(f, ref args) = tree.exprs[end as usize].e else { return };
        let &[receiver] = &args[..] else { return };
        let len = cx.called(tree, f).is_some_and(|d| cx.name(d) == "len" && matches!(cx.crate_of(d), "core" | "alloc"));
        let same = local(tree, slice).is_some() && local(tree, slice) == local(tree, receiver);
        let element = ty(tree, place);
        expr::int(cx, tree, start) == Some(0)
            && len
            && same
            && local(tree, index) == Some(bound)
            && steady(cx, tree, value, bound)
            && cx.low.c.has_trait(clone, &[element]) == Tri::Yes
    } else {
        let E::Deref(target) = tree.exprs[place as usize].e else { return };
        let element = ty(tree, place);
        let slice = match cx.kind(ty(tree, over)) {
            Kind::Ref(true, t) => matches!(cx.kind(t), Kind::Slice(_) | Kind::Array(..)) || matches!(cx.adt(t), Some(("Vec", "alloc"))),
            _ => false,
        };
        slice && local(tree, target) == Some(bound) && steady(cx, tree, value, bound) && cx.low.c.has_trait(clone, &[element]) == Tri::Yes
    };
    if found {
        cx.emit(&FILL, expr::at(tree, k), "manually filling a slice", vec![(NOWHERE, "help: try: `.fill(..)`".into())]);
    }
}

/// An end of the range that the body changes.
fn range_bound(cx: &mut Cx, tree: &Tree, over: Id, body: Id) {
    let Some((start, end)) = range(cx, tree, over) else { return };
    let ends: Vec<u32> = [start, end].into_iter().filter_map(|x| local(tree, x)).collect();
    if ends.is_empty() {
        return;
    }
    let inside = expr::subtree(cx, tree, body);
    // Where the loop ends right after, it does not matter.
    if inside.iter().any(|&x| matches!(tree.exprs[x as usize].e, E::Break(..) | E::Return(_))) {
        return;
    }
    for x in inside {
        let place = match tree.exprs[x as usize].e {
            E::Assign(place, _) | E::AssignOp(_, place, _) | E::Ref(true, place) => place,
            _ => continue,
        };
        if local(tree, place).is_some_and(|l| ends.contains(&l)) && written(cx, tree, x) {
            let help = "note: the range of the loop is unchanged".to_string();
            cx.emit(&RANGE_BOUND, expr::at(tree, x), "attempt to mutate range bound within loop", vec![(NOWHERE, help)]);
        }
    }
}

/// `while flag.load(..) {}`
fn spin(cx: &mut Cx, tree: &Tree, condition: Id, body: Id) {
    if !matches!(tree.exprs[body as usize].e, E::Block(ref stmts, None) if stmts.is_empty()) || !written(cx, tree, body) {
        return;
    }
    let mut x = condition;
    loop {
        x = match tree.exprs[x as usize].e {
            E::Not(y) | E::Coerce(y) => y,
            _ => match expr::binary(cx, tree, x) {
                Some((K::Eq | K::Ne, a, _)) => a,
                _ => break,
            },
        };
    }
    // `.is_ok()` and `.is_err()` of the result of an exchange.
    if let E::Call(f, ref args) = tree.exprs[x as usize].e
        && args.len() == 1
        && cx.called(tree, f).is_some_and(|d| matches!(cx.name(d), "is_ok" | "is_err"))
    {
        x = expr::unadjusted(tree, args[0]);
    }
    let E::Call(f, _) = tree.exprs[x as usize].e else { return };
    let Some(d) = cx.called(tree, f) else { return };
    if !matches!(cx.name(d), "load" | "compare_exchange" | "compare_exchange_weak") {
        return;
    }
    let Some(MethodOf::Type(this)) = cx.method_of(d) else { return };
    if cx.adt(this).is_some_and(|a| a.0.starts_with("Atomic") && a.1 == "core") {
        let help = "help: try: `{ std::hint::spin_loop() }`".to_string();
        cx.emit(&SPIN, expr::at(tree, body), "busy-waiting loop should at least have a spin loop hint", vec![(NOWHERE, help)]);
    }
}

/// `for x in v.into_iter()`
fn into_iter(cx: &mut Cx, tree: &Tree, over: Id) {
    let E::Call(f, ref args) = tree.exprs[over as usize].e else { return };
    let &[receiver] = &args[..] else { return };
    if expr::node(cx, tree, over) != K::Method {
        return;
    }
    let Some(d) = cx.called(tree, f) else { return };
    if cx.name(d) != "into_iter" || !matches!(cx.method_of(d), Some(MethodOf::Trait("IntoIterator", "core"))) {
        return;
    }
    let receiver = expr::unadjusted(tree, receiver);
    // `for x in *r` would be less clear.
    if matches!(cx.kind(ty(tree, receiver)), Kind::Ref(_, t) if matches!(cx.kind(t), Kind::Ref(..))) {
        return;
    }
    let help = format!("help: to write this more concisely, try: `{}`", expr::snippet(cx, tree, receiver));
    let text = "it is more concise to loop over containers instead of using explicit iteration methods";
    cx.emit(&INTO_ITER, expr::at(tree, over), text, vec![(NOWHERE, help)]);
}
