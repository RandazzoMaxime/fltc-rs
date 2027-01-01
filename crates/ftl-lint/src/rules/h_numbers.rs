//! Arithmetic and casts that say less than they seem to: a midpoint by hand, a comparison with what the type
//! before a cast cannot be, and a pointer cast to a stricter alignment.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::{Kind, Ty};

use crate::rules::mutil::*;
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, expr, lint, parents};

static MIDPOINT: Lint = lint("clippy::manual_midpoint", Group::Pedantic);
static UPCAST: Lint = lint("clippy::invalid_upcast_comparisons", Group::Pedantic);
static ALIGNMENT: Lint = lint("clippy::cast_ptr_alignment", Group::Pedantic);

pub static RULES: &[Rule] = &[Rule { lints: &[&MIDPOINT, &UPCAST, &ALIGNMENT], pass: Pass::Body(numbers) }];

fn numbers(cx: &mut Cx, tree: &Tree) {
    for k in 0..tree.exprs.len() as Id {
        let at = tree.spans[k as usize];
        if macro_written(cx, at) {
            continue;
        }
        if let Some((op, a, b)) = expr::binary(cx, tree, k) {
            midpoint(cx, tree, k, op, a, b);
            if matches!(op, K::Eq | K::Ne | K::Lt | K::Le | K::Gt | K::Ge) {
                upcast(cx, tree, k, op, a, b);
            }
        }
        match tree.exprs[k as usize].e {
            E::Cast(y) => alignment(cx, tree, k, ty(tree, y), ty(tree, k)),
            _ => {
                if let Some(m) = mcall(cx, tree, k)
                    && m.std
                    && m.name == "cast"
                    && m.args.is_empty()
                    && crate::syntax::snippet(cx.low.c.r.s, at.0, at.1).contains("cast::<")
                {
                    alignment(cx, tree, k, ty(tree, m.recv), ty(tree, k));
                }
            }
        }
    }
}

fn literal(tree: &Tree, x: Id, int: u128, float: &str) -> bool {
    match tree.exprs[x as usize].e {
        E::Int(n) => n.get() == int && is_prim_int(tree, x),
        E::Float(ref s) => !float.is_empty() && s.trim_end_matches("f32").trim_end_matches("f64").trim_end_matches('_') == float,
        _ => false,
    }
}

fn midpoint(cx: &mut Cx, tree: &Tree, k: Id, op: K, a: Id, b: Id) {
    let (sum, unsigned) = match op {
        K::Div if literal(tree, b, 2, "2.0") || literal(tree, b, 2, "2.") => (a, false),
        K::Mul if literal(tree, a, u128::MAX, "0.5") => (b, false),
        K::Mul if literal(tree, b, u128::MAX, "0.5") => (a, false),
        K::Shr if literal(tree, b, 1, "") => (a, true),
        _ => return,
    };
    if in_macro(cx, tree, a) || in_macro(cx, tree, b) {
        return;
    }
    let Some((K::Add, l, r)) = expr::binary(cx, tree, peel_block(tree, sum)) else { return };
    let added = |cx: &mut Cx, x: Id| matches!(expr::binary(cx, tree, x), Some((K::Add, ..)));
    let t = ty(tree, l);
    // `(x + 1) / 2` rounds up a division.
    if added(cx, l) || added(cx, r) || ty(tree, r) != t || literal(tree, l, 1, "") || literal(tree, r, 1, "") {
        return;
    }
    let Some(name) = expr::prim_name(cx, t) else { return };
    let known = match name.as_bytes()[0] {
        b'u' => cx.msrv_is(1, 85),
        b'f' => !unsigned && matches!(name, "f32" | "f64") && cx.msrv_is(1, 85),
        b'i' => !unsigned && cx.msrv_is(1, 87),
        _ => false,
    };
    if !known || expr::in_const(cx) {
        return;
    }
    let help = format!("help: use `{name}::midpoint` instead: `{name}::midpoint({}, {})`", text(cx, tree, l), text(cx, tree, r));
    cx.emit(&MIDPOINT, tree.spans[k as usize], "manual implementation of `midpoint` which can overflow", vec![(NOWHERE, help)]);
}

/// The bounds of what is cast, if the cast changes the size.
fn bounds(cx: &Cx, tree: &Tree, x: Id) -> Option<(i128, i128)> {
    let E::Cast(y) = tree.exprs[x as usize].e else { return None };
    let (from, to) = (ty(tree, y), ty(tree, x));
    if !expr::is_integer(cx, from) {
        return None;
    }
    let bits = expr::bits(cx, from)?;
    if expr::bits(cx, to) == Some(bits) || bits >= 127 {
        return None;
    }
    Some(if expr::is_signed(cx, from) { (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1) } else { (0, (1i128 << bits) - 1) })
}

fn upcast(cx: &mut Cx, tree: &Tree, k: Id, op: K, a: Id, b: Id) {
    // As `x < y` or `x <= y`.
    let (op, a, b) = match op {
        K::Gt => (K::Lt, b, a),
        K::Ge => (K::Le, b, a),
        _ => (op, a, b),
    };
    for (cast, other, invert) in [(a, b, false), (b, a, true)] {
        let Some((lb, ub)) = bounds(cx, tree, cast) else { continue };
        let Some(v) = expr::int(cx, tree, other) else { continue };
        let result = match op {
            K::Eq | K::Ne => (v < lb || ub < v).then_some(op == K::Ne),
            K::Lt if invert && v < lb || !invert && ub < v => Some(true),
            K::Lt if !invert && v <= lb || invert && ub <= v => Some(false),
            K::Le if invert && v <= lb || !invert && ub <= v => Some(true),
            K::Le if !invert && v < lb || invert && ub < v => Some(false),
            _ => None,
        };
        if let Some(result) = result {
            let msg = format!("because of the numeric bounds on `{}` prior to casting, this expression is always {result}", text(cx, tree, cast));
            cx.emit(&UPCAST, tree.spans[k as usize], msg, vec![]);
        }
    }
}

fn alignment(cx: &mut Cx, tree: &Tree, k: Id, from: Ty, to: Ty) {
    let (Kind::Ptr(_, a), Kind::Ptr(_, b)) = (cx.kind(from), cx.kind(to)) else { return };
    // What is behind `c_void` is trusted.
    if cx.adt(a).is_some_and(|x| x.0 == "c_void") || [a, b].iter().any(|&t| !cx.low.c.is_sized(t) || generic(cx, t)) {
        return;
    }
    let (from_layout, to_layout) = (cx.low.layout(a), cx.low.layout(b));
    if from_layout.size == 0 || from_layout.align >= to_layout.align {
        return;
    }
    let up = parents(tree);
    let p = up[k as usize];
    if p != Id::MAX && path_call(cx, tree, p).is_some_and(|c| matches!(std_name(cx, c.0), "read_unaligned" | "write_unaligned")) {
        return;
    }
    let msg = format!(
        "casting from `{}` to a more-strictly-aligned pointer (`{}`) ({} < {} bytes)",
        cx.low.c.show(from),
        cx.low.c.show(to),
        from_layout.align,
        to_layout.align
    );
    cx.emit(&ALIGNMENT, tree.spans[k as usize], msg, vec![]);
}

fn generic(cx: &Cx, t: Ty) -> bool {
    match cx.kind(t) {
        Kind::Param(..) | Kind::Error | Kind::Assoc(..) => true,
        Kind::Array(t, _) => generic(cx, t),
        Kind::Tuple(l) => cx.low.c.t.get(l).iter().any(|&t| generic(cx, t)),
        Kind::Adt(_, l) => cx.low.c.t.get(l).iter().any(|&t| generic(cx, t)),
        _ => false,
    }
}
