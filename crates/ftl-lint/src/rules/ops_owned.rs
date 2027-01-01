//! An operator whose operands cost more than needed, or that a method says.

use ftl_syntax::Kind as K;
use ftl_types::infer::Tri;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::{Kind, Ty};

use crate::expr::{self, ty, written};
use crate::{Cx, Group, Lint, MethodOf, NOWHERE, Pass, Rule, lint};

static CMP_OWNED: Lint = lint("clippy::cmp_owned", Group::Perf);
static DIVISION: Lint = lint("clippy::integer_division", Group::Restriction);
static VERBOSE_MASK: Lint = lint("clippy::verbose_bit_mask", Group::Pedantic);

pub static RULES: &[Rule] = &[Rule { lints: &[&CMP_OWNED, &DIVISION, &VERBOSE_MASK], pass: Pass::Body(operators) }];

fn operators(cx: &mut Cx, tree: &Tree) {
    for k in expr::walk(cx, tree).order {
        let Some((op, a, b)) = expr::binary(cx, tree, k) else { continue };
        if !written(cx, tree, k) {
            continue;
        }
        match op {
            K::Eq | K::Ne | K::Lt | K::Le | K::Gt | K::Ge => {
                owned(cx, tree, a, b);
                owned(cx, tree, b, a);
                if op == K::Eq {
                    verbose_mask(cx, tree, k, a, b);
                }
            }
            K::Div if expr::is_integer(cx, ty(tree, a)) && expr::is_integer(cx, ty(tree, b)) => {
                let help = "help: consider using floats or `checked_div`, or allow the lint if the loss is meant".to_string();
                cx.emit(&DIVISION, expr::at(tree, k), "integer division", vec![(NOWHERE, help)]);
            }
            _ => {}
        }
    }
}

/// `x.to_string() == y`, where `x` can be compared as it is.
fn owned(cx: &mut Cx, tree: &Tree, x: Id, other: Id) {
    let x = expr::unadjusted(tree, x);
    let E::Call(f, ref args) = tree.exprs[x as usize].e else { return };
    let &[argument] = &args[..] else { return };
    let Some(d) = cx.called(tree, f) else { return };
    let method = expr::node(cx, tree, x) == K::Method;
    let makes = match (cx.name(d), cx.method_of(d)) {
        ("to_string", Some(MethodOf::Trait("ToString", "alloc"))) | ("to_owned", Some(MethodOf::Trait("ToOwned", "alloc"))) => method,
        ("from_str", Some(MethodOf::Trait("FromStr", "core"))) => !method,
        ("from", Some(MethodOf::Trait("From", "core"))) => {
            let copy = cx.low.c.lang.copy;
            !method && cx.low.c.has_trait(copy, &[ty(tree, x)]) != Tri::Yes
        }
        _ => false,
    };
    if !makes || !written(cx, tree, x) {
        return;
    }
    let argument = expr::unadjusted(tree, argument);
    let from = ty(tree, argument);
    let other = expr::unadjusted(tree, other);
    let to = ty(tree, other);
    let equal = cx.low.c.lang.partial_eq;
    let compares = |cx: &mut Cx, a: Ty, b: Ty| cx.low.c.has_trait(equal, &[a, b]) == Tri::Yes || cx.low.c.has_trait(equal, &[b, a]) == Tri::Yes;
    let inner = match cx.kind(from) {
        Kind::Ref(_, t) => Some(t),
        _ => None,
    };
    if !compares(cx, from, to) && !inner.is_some_and(|t| compares(cx, t, to)) {
        return;
    }
    cx.emit(&CMP_OWNED, expr::at(tree, x), "this creates an owned instance just for comparison", vec![]);
}

/// `x & 15 == 0`
fn verbose_mask(cx: &mut Cx, tree: &Tree, k: Id, left: Id, right: Id) {
    if expr::int(cx, tree, right) != Some(0) || expr::node(cx, tree, right) != K::Literal {
        return;
    }
    let Some((K::BitAnd, a, b)) = expr::binary(cx, tree, left) else { return };
    // Only a mask written as a number.
    let Some(mask) = expr::int(cx, tree, b).filter(|_| expr::node(cx, tree, b) == K::Literal) else { return };
    if mask < 2 || mask & (mask + 1) != 0 || !expr::is_integer(cx, ty(tree, a)) {
        return;
    }
    let help = format!("help: try: `{}.trailing_zeros() >= {}`", expr::snippet(cx, tree, a), mask.count_ones());
    cx.emit(&VERBOSE_MASK, expr::at(tree, k), "bit mask could be simplified with a call to `trailing_zeros`", vec![(NOWHERE, help)]);
}
