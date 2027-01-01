//! Operators whose result does not depend on one side, or on neither.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::Kind;

use crate::expr::{self, is_integer, symbol, ty, written};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static IDENTITY_OP: Lint = lint("clippy::identity_op", Group::Complexity);
static ERASING_OP: Lint = lint("clippy::erasing_op", Group::Correctness);
static EQ_OP: Lint = lint("clippy::eq_op", Group::Correctness);
static MODULO_ONE: Lint = lint("clippy::modulo_one", Group::Correctness);

pub static RULES: &[Rule] = &[Rule { lints: &[&IDENTITY_OP, &ERASING_OP, &EQ_OP, &MODULO_ONE], pass: Pass::Body(operators) }];

fn operators(cx: &mut Cx, tree: &Tree) {
    for k in expr::walk(cx, tree).order {
        let Some((op, a, b)) = expr::binary(cx, tree, k) else { continue };
        if !written(cx, tree, k) {
            continue;
        }
        let at = expr::at(tree, k);
        if op == K::Rem {
            let t = ty(tree, b);
            let msg = match expr::int(cx, tree, b) {
                Some(-1) if expr::is_signed(cx, t) => "any number modulo -1 will panic/overflow or result in 0",
                Some(1) => "any number modulo 1 will be 0",
                _ => "",
            };
            if !msg.is_empty() {
                cx.emit(&MODULO_ONE, at, msg, vec![]);
            }
        }
        // `!x == x` where `x` is from a macro is left alone.
        let not_of_macro = |x: Id| matches!(tree.exprs[x as usize].e, E::Not(y) if !written(cx, tree, y));
        if !not_of_macro(a)
            && !not_of_macro(b)
            && matches!(op, K::Sub | K::Div | K::Eq | K::Lt | K::Le | K::Gt | K::Ge | K::Ne | K::And | K::LogicOr | K::BitXor | K::BitAnd | K::BitOr)
            && written(cx, tree, a)
            && written(cx, tree, b)
            && expr::same(cx, tree, a, b)
            && !cx.in_test()
        {
            let mut notes = vec![];
            if op == K::Ne && expr::is_float(cx, ty(tree, a)) {
                notes.push((NOWHERE, "note: if you intended to check if the operand is NaN, use `.is_nan()` instead".into()));
            }
            cx.emit(&EQ_OP, at, format!("equal expressions as operands to `{}`", symbol(op)), notes);
        }
        erasing(cx, tree, k, op, a, b);
        identity(cx, tree, k, op, a, b);
    }
}

fn peeled(cx: &Cx, t: ftl_types::ty::Ty) -> ftl_types::ty::Ty {
    cx.peel(t)
}

fn erasing(cx: &mut Cx, tree: &Tree, k: Id, op: K, a: Id, b: Id) {
    let pairs: &[(Id, Id)] = match op {
        K::Mul | K::BitAnd => &[(a, b), (b, a)],
        K::Div => &[(a, b)],
        _ => return,
    };
    for &(zero, other) in pairs {
        if expr::written_int(cx, tree, zero) == Some(0) && peeled(cx, ty(tree, other)) == peeled(cx, ty(tree, k)) {
            cx.emit(&ERASING_OP, expr::at(tree, k), "this operation will always return zero. This is likely not the intended outcome", vec![]);
        }
    }
}

/// The value behind the references of an operand.
fn operand(cx: &mut Cx, tree: &Tree, mut x: Id) -> Option<i128> {
    while let E::Ref(false, y) = tree.exprs[x as usize].e {
        x = y;
    }
    expr::written_int(cx, tree, x)
}

fn all_ones(cx: &Cx, t: ftl_types::ty::Ty) -> Option<i128> {
    if expr::is_signed(cx, t) {
        return Some(-1);
    }
    let n = expr::bits(cx, t)?;
    (n < 127).then(|| (1i128 << n) - 1)
}

/// An associated function of a trait that says what it returns only from where it is used.
fn infers_its_type(cx: &mut Cx, tree: &Tree, mut x: Id) -> bool {
    while let E::Ref(false, y) = tree.exprs[x as usize].e {
        x = y;
    }
    if let E::Call(f, _) = tree.exprs[x as usize].e
        && expr::node(cx, tree, x) == K::Call
        && let Some(d) = cx.called(tree, f)
    {
        return cx.def(cx.def(d).parent).kind == K::Trait;
    }
    false
}

fn identity(cx: &mut Cx, tree: &Tree, k: Id, op: K, a: Id, b: Id) {
    let int = |cx: &Cx, x: Id| is_integer(cx, cx.peel(ty(tree, x)));
    if !int(cx, a) || !int(cx, b) || infers_its_type(cx, tree, a) || infers_its_type(cx, tree, b) {
        return;
    }
    let (va, vb) = (operand(cx, tree, a), operand(cx, tree, b));
    // `1 << 0` is common in code with bits.
    if op == K::Shl && vb == Some(0) && va == Some(1) {
        return;
    }
    let is = |v: Option<i128>, x: Id, m: i8, cx: &Cx| match v {
        Some(v) => match m {
            0 => v == 0,
            1 => v == 1,
            _ => all_ones(cx, cx.peel(ty(tree, x))) == Some(v),
        },
        None => false,
    };
    let left = match op {
        K::Add | K::BitOr | K::BitXor => is(va, a, 0, cx),
        K::Mul => is(va, a, 1, cx),
        K::BitAnd => is(va, a, -1, cx),
        _ => false,
    };
    let right = match op {
        K::Add | K::BitOr | K::BitXor | K::Shl | K::Shr | K::Sub => is(vb, b, 0, cx),
        K::Mul | K::Div => is(vb, b, 1, cx),
        K::BitAnd => is(vb, b, -1, cx),
        _ => false,
    };
    let kept = if left {
        b
    } else if right || op == K::Rem && matches!((va, vb), (Some(x), Some(y)) if x.unsigned_abs() < y.unsigned_abs()) {
        a
    } else {
        return;
    };
    let mut text = expr::snippet(cx, tree, kept).to_string();
    if matches!(cx.kind(ty(tree, kept)), Kind::Ref(..)) {
        text = format!("*{text}");
    }
    cx.emit(&IDENTITY_OP, expr::at(tree, k), "this operation has no effect", vec![(NOWHERE, format!("help: consider reducing it to: `{text}`"))]);
}
