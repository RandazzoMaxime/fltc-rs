//! Comparisons whose result is known, or that say in two steps what one operator says.

use std::cmp::Ordering;

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};

use crate::expr::{self, Value, symbol, ty, written};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static DOUBLE: Lint = lint("clippy::double_comparisons", Group::Complexity);
static IMPOSSIBLE: Lint = lint("clippy::impossible_comparisons", Group::Correctness);
static REDUNDANT: Lint = lint("clippy::redundant_comparisons", Group::Correctness);
static ABSURD: Lint = lint("clippy::absurd_extreme_comparisons", Group::Correctness);

pub static RULES: &[Rule] = &[Rule { lints: &[&DOUBLE, &IMPOSSIBLE, &REDUNDANT, &ABSURD], pass: Pass::Body(comparisons) }];

fn comparisons(cx: &mut Cx, tree: &Tree) {
    for k in expr::walk(cx, tree).order {
        let Some((op, a, b)) = expr::binary(cx, tree, k) else { continue };
        if !written(cx, tree, k) {
            continue;
        }
        match op {
            K::And => {
                double(cx, tree, k, op, a, b);
                ranges(cx, tree, k, a, b);
            }
            K::LogicOr => double(cx, tree, k, op, a, b),
            K::Lt | K::Le | K::Gt | K::Ge | K::Eq | K::Ne => {
                absurd(cx, tree, k, op, a, b);
            }
            _ => {}
        }
    }
}

fn double(cx: &mut Cx, tree: &Tree, k: Id, op: K, left: Id, right: Id) {
    let (Some((l, a, b)), Some((r, c, d))) = (expr::binary(cx, tree, left), expr::binary(cx, tree, right)) else { return };
    if !expr::same(cx, tree, a, c) || !expr::same(cx, tree, b, d) {
        return;
    }
    let joined = match (op, l, r) {
        (K::LogicOr, K::Eq, K::Lt) | (K::LogicOr, K::Lt, K::Eq) => K::Le,
        (K::LogicOr, K::Eq, K::Gt) | (K::LogicOr, K::Gt, K::Eq) => K::Ge,
        (K::LogicOr, K::Lt, K::Gt) | (K::LogicOr, K::Gt, K::Lt) => K::Ne,
        (K::And, K::Le, K::Ge) | (K::And, K::Ge, K::Le) => K::Eq,
        (K::And, K::Ne, K::Ge) | (K::And, K::Ge, K::Ne) => K::Gt,
        (K::And, K::Ne, K::Le) | (K::And, K::Le, K::Ne) => K::Lt,
        _ => return,
    };
    let help = format!("help: try: `{} {} {}`", expr::snippet(cx, tree, a), symbol(joined), expr::snippet(cx, tree, b));
    cx.emit(&DOUBLE, expr::at(tree, k), "this binary expression can be simplified", vec![(NOWHERE, help)]);
}

/// A comparison of an expression with a constant, turned so that the constant is on the right.
fn to_constant(cx: &mut Cx, tree: &Tree, x: Id) -> Option<(K, Id, Id, Value)> {
    let (op, a, b) = expr::binary(cx, tree, x)?;
    if !matches!(op, K::Lt | K::Le | K::Gt | K::Ge) {
        return None;
    }
    match (expr::constant(cx, tree, a), expr::constant(cx, tree, b)) {
        (Some(_), Some(_)) => None,
        (_, Some(v)) => Some((op, a, b, v)),
        (Some(v), _) => Some((mirrored(op), b, a, v)),
        _ => None,
    }
}

fn mirrored(op: K) -> K {
    match op {
        K::Lt => K::Gt,
        K::Le => K::Ge,
        K::Gt => K::Lt,
        K::Ge => K::Le,
        k => k,
    }
}

fn ranges(cx: &mut Cx, tree: &Tree, k: Id, left: Id, right: Id) {
    let (Some((l, x, c, v)), Some((r, y, d, w))) = (to_constant(cx, tree, left), to_constant(cx, tree, right)) else { return };
    if ty(tree, c) != ty(tree, d) || !expr::same(cx, tree, x, y) {
        return;
    }
    let Some(order) = v.compared(w) else { return };
    let inclusive = |k: K| matches!(k, K::Le | K::Ge);
    if order == Ordering::Equal && inclusive(l) && inclusive(r) {
        return;
    }
    let less = |k: K| matches!(k, K::Lt | K::Le);
    if less(l) == less(r) {
        let left_useless = if order == Ordering::Equal { inclusive(l) } else { less(l) == (order == Ordering::Greater) };
        let (side, first, second) = if left_useless { ("left", right, left) } else { ("right", left, right) };
        let note = format!(
            "note: `if `{}` evaluates to true, {}` will always evaluate to true as well",
            expr::snippet(cx, tree, first),
            expr::snippet(cx, tree, second)
        );
        let text = format!("{side}-hand side of `&&` operator has no effect");
        cx.emit(&REDUNDANT, expr::at(tree, k), text, vec![(NOWHERE, note)]);
        return;
    }
    let possible = if less(l) { order == Ordering::Greater } else { order == Ordering::Less };
    if !possible {
        let (x, c, d) = (expr::snippet(cx, tree, x), expr::snippet(cx, tree, c), expr::snippet(cx, tree, d));
        let note = match order {
            Ordering::Less => format!("note: since `{c}` < `{d}`, the expression evaluates to false for any value of `{x}`"),
            Ordering::Equal => format!("note: `{x}` cannot simultaneously be greater than and less than `{c}`"),
            Ordering::Greater => format!("note: since `{c}` > `{d}`, the expression evaluates to false for any value of `{x}`"),
        };
        cx.emit(&IMPOSSIBLE, expr::at(tree, k), "boolean expression will never evaluate to 'true'", vec![(NOWHERE, note)]);
    }
}

/// Whether the value is the least (`false`) or greatest of its type.
fn extreme(cx: &mut Cx, tree: &Tree, x: Id) -> Option<bool> {
    let t = ty(tree, x);
    if t == ftl_types::ty::BOOL {
        return match tree.exprs[x as usize].e {
            E::Int(n) => Some(n.get() != 0),
            _ => None,
        };
    }
    if !expr::is_integer(cx, t) {
        return None;
    }
    let v = expr::int(cx, tree, x)?;
    let n = expr::bits(cx, t)?;
    let (min, max) = match (expr::is_signed(cx, t), n) {
        (true, 128) => (i128::MIN, i128::MAX),
        (true, _) => (-(1i128 << (n - 1)), (1i128 << (n - 1)) - 1),
        (false, 0..127) => (0, (1i128 << n) - 1),
        _ => (0, -1),
    };
    if v == min {
        Some(false)
    } else {
        (v == max).then_some(true)
    }
}

/// A cast from `usize` to a fixed width or the reverse, whose extremes depend on the target.
fn between_widths(cx: &Cx, tree: &Tree, x: Id) -> bool {
    let E::Cast(y) = tree.exprs[x as usize].e else { return false };
    let size = |t| expr::prim_name(cx, t).is_some_and(|n| n.ends_with("size"));
    size(ty(tree, y)) != size(ty(tree, x))
}

fn absurd(cx: &mut Cx, tree: &Tree, k: Id, op: K, left: Id, right: Id) {
    if ty(tree, left) != ty(tree, right) || between_widths(cx, tree, left) || between_widths(cx, tree, right) {
        return;
    }
    let (less, a, b) = match op {
        K::Lt => (true, left, right),
        K::Gt => (true, right, left),
        K::Le => (false, left, right),
        K::Ge => (false, right, left),
        _ => return,
    };
    let (x, y) = (extreme(cx, tree, a), extreme(cx, tree, b));
    enum Says {
        Never,
        Always,
        Equal,
    }
    let (culprit, max, says) = if less {
        if x == Some(true) {
            (a, true, Says::Never)
        } else if y == Some(false) {
            (b, false, Says::Never)
        } else {
            return;
        }
    } else if x == Some(false) {
        (a, false, Says::Always)
    } else if x == Some(true) {
        (a, true, Says::Equal)
    } else if let Some(y) = y {
        (b, y, if y { Says::Always } else { Says::Equal })
    } else {
        return;
    };
    let conclusion = match says {
        Says::Never => "this comparison is always false".to_string(),
        Says::Always => "this comparison is always true".to_string(),
        Says::Equal => format!(
            "the case where the two sides are not equal never occurs, consider using `{} == {}` instead",
            expr::snippet(cx, tree, left),
            expr::snippet(cx, tree, right)
        ),
    };
    let which = if max { "maximum" } else { "minimum" };
    let help = format!("help: because `{}` is the {which} value for this type, {conclusion}", expr::snippet(cx, tree, culprit));
    let text = "this comparison involving the minimum or maximum element for this type contains a case that is always true or always false";
    cx.emit(&ABSURD, expr::at(tree, k), text, vec![(NOWHERE, help)]);
}
