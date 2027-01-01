//! `manual_abs_diff`, `manual_is_finite`, `manual_is_infinite`, `match_result_ok` and `main_recursion`.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, P, Tree};
use ftl_types::ty::Kind;

use super::mutil::{mcall, peel_block, same, std_adt, std_name, strip, text};
use crate::expr::{at, binary};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static ABS_DIFF: Lint = lint("clippy::manual_abs_diff", Group::Complexity);
static FINITE: Lint = lint("clippy::manual_is_finite", Group::Style);
static INFINITE: Lint = lint("clippy::manual_is_infinite", Group::Style);
static RESULT_OK: Lint = lint("clippy::match_result_ok", Group::Style);
static MAIN: Lint = lint("clippy::main_recursion", Group::Style);

pub static RULES: &[Rule] = &[
    Rule { lints: &[&ABS_DIFF, &FINITE, &INFINITE], pass: Pass::Body(values) },
    Rule { lints: &[&RESULT_OK, &MAIN], pass: Pass::Body(calls) },
];

/// `a - b`, or `(a - b) as u32` for signed integers.
fn difference(cx: &Cx, tree: &Tree, x: Id, a: Id, b: Id, signed: bool) -> bool {
    let mut x = peel_block(tree, x);
    if signed {
        let E::Cast(y) = tree.exprs[x as usize].e else { return false };
        let Kind::Prim(p) = cx.kind(tree.exprs[x as usize].ty) else { return false };
        if !ftl_resolve::PRIMITIVES[p as usize].starts_with('u') {
            return false;
        }
        x = y;
    }
    matches!(binary(cx, tree, x), Some((K::Sub, l, r)) if same(cx, tree, l, a) && same(cx, tree, r, b))
}

fn abs_diff(cx: &mut Cx, tree: &Tree, k: Id) {
    let E::If(cond, then, Some(other)) = tree.exprs[k as usize].e else { return };
    let Some((op, l, r)) = binary(cx, tree, cond) else { return };
    let (a, b) = match op {
        K::Gt | K::Ge => (l, r),
        K::Lt | K::Le => (r, l),
        _ => return,
    };
    let t = cx.peel(tree.exprs[a as usize].ty);
    if t != cx.peel(tree.exprs[b as usize].ty) {
        return;
    }
    let (ok, signed) = match cx.kind(t) {
        Kind::Prim(p) if ftl_types::ty::is_int(p) => (cx.msrv_is(1, 60), ftl_resolve::PRIMITIVES[p as usize].starts_with('i')),
        _ => (std_adt(cx, t) == "Duration" && cx.msrv_is(1, 81), false),
    };
    if ok && difference(cx, tree, then, a, b, signed) && difference(cx, tree, other, b, a, signed) {
        let help = format!("help: replace with `abs_diff`: `{}.abs_diff({})`", text(cx, tree, a), text(cx, tree, b));
        cx.emit(&ABS_DIFF, at(tree, k), "manual absolute difference pattern without using `abs_diff`", vec![(NOWHERE, help)]);
    }
}

/// `x == f64::INFINITY`: the operator, `x` and whether the infinity is the negative one.
fn against_infinity(cx: &Cx, tree: &Tree, x: Id) -> Option<(K, Id, bool)> {
    let (op, a, b) = binary(cx, tree, x)?;
    let infinity = |x: Id| match tree.exprs[strip(tree, x) as usize].e {
        E::Const(d, _) => match std_name(cx, d) {
            "INFINITY" => Some(false),
            "NEG_INFINITY" => Some(true),
            _ => None,
        },
        _ => None,
    };
    match (infinity(a), infinity(b)) {
        (None, Some(neg)) => Some((op, a, neg)),
        (Some(neg), None) => Some((op, b, neg)),
        _ => None,
    }
}

fn values(cx: &mut Cx, tree: &Tree) {
    for k in 0..tree.exprs.len() as Id {
        let span = at(tree, k);
        if cx.macro_written(span) {
            continue;
        }
        abs_diff(cx, tree, k);
        let Some((op @ (K::And | K::LogicOr), l, r)) = binary(cx, tree, k) else { continue };
        let (Some(l), Some(r)) = (against_infinity(cx, tree, l), against_infinity(cx, tree, r)) else { continue };
        if l.2 == r.2 || l.0 != r.0 || !same(cx, tree, l.1, r.1) {
            continue;
        }
        let (lint, what, method) = match (op, l.0) {
            (K::LogicOr, K::Eq) => (&INFINITE, "infinite", "is_infinite"),
            (K::And, K::Ne) => (&FINITE, "finite", "is_finite"),
            _ => continue,
        };
        let help = format!("help: use the dedicated method instead: `{}.{method}()`", text(cx, tree, l.1));
        cx.emit(lint, span, format!("manually checking if a float is {what}"), vec![(NOWHERE, help)]);
    }
}

fn calls(cx: &mut Cx, tree: &Tree) {
    for k in 0..tree.exprs.len() as Id {
        match tree.exprs[k as usize].e {
            E::Let(p, init) => {
                let P::Adt(d, _) = tree.pats[p as usize].p else { continue };
                if std_name(cx, d) != "Some" {
                    continue;
                }
                if let Some(m) = mcall(cx, tree, init)
                    && m.is("Result", "ok")
                    && std_adt(cx, cx.peel(tree.exprs[m.recv as usize].ty)) == "Result"
                    && !cx.macro_written(at(tree, k))
                {
                    let help = "help: consider matching on `Ok(..)` and removing the call to `ok` instead";
                    cx.emit(&RESULT_OK, m.at, "matching on `Some` with `ok()` is redundant", vec![(NOWHERE, help.into())]);
                }
            }
            E::Call(f, ref args) if args.is_empty() => {
                let Some(d) = cx.called(tree, f) else { continue };
                if cx.name(d) == "main" && cx.def(d).kind == K::Fn && cx.def(d).parent == cx.low.c.r.roots[cx.krate() as usize] && !cx.macro_written(at(tree, k)) {
                    let help = "help: consider using another function for this recursion";
                    cx.emit(&MAIN, at(tree, f), "recursing into entrypoint `main`", vec![(NOWHERE, help.into())]);
                }
            }
            _ => {}
        }
    }
}
