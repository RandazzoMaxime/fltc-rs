//! References that an operator does not need.

use ftl_syntax::Kind as K;
use ftl_types::infer::Tri;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::{Kind, Ty};

use crate::expr::{self, ty, written};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static OP_REF: Lint = lint("clippy::op_ref", Group::Style);

pub static RULES: &[Rule] = &[Rule { lints: &[&OP_REF], pass: Pass::Body(op_ref) }];

fn op_ref(cx: &mut Cx, tree: &Tree) {
    for k in expr::walk(cx, tree).order {
        let Some((op, a, b)) = expr::binary(cx, tree, k) else { continue };
        if written(cx, tree, k) {
            check(cx, tree, k, op, a, b);
        }
    }
}

/// The trait of the operator, by its name, and whether it compares, which takes references itself.
fn of(op: K) -> Option<(&'static str, bool)> {
    Some(match op {
        K::Add => ("Add", false),
        K::Sub => ("Sub", false),
        K::Mul => ("Mul", false),
        K::Div => ("Div", false),
        K::Rem => ("Rem", false),
        K::BitXor => ("BitXor", false),
        K::BitAnd => ("BitAnd", false),
        K::BitOr => ("BitOr", false),
        K::Shl => ("Shl", false),
        K::Shr => ("Shr", false),
        K::Eq | K::Ne => ("PartialEq", true),
        K::Lt | K::Le | K::Ge | K::Gt => ("PartialOrd", true),
        _ => return None,
    })
}

/// What a written `&x` borrows.
fn borrowed(cx: &Cx, tree: &Tree, x: Id) -> Option<Id> {
    match tree.exprs[expr::unadjusted(tree, x) as usize].e {
        E::Ref(false, y) if expr::node(cx, tree, expr::unadjusted(tree, x)) == K::Ref => Some(y),
        _ => None,
    }
}

fn literal(cx: &Cx, tree: &Tree, x: Id) -> bool {
    expr::node(cx, tree, expr::unadjusted(tree, x)) == K::Literal
}

fn check(cx: &mut Cx, tree: &Tree, k: Id, op: K, left: Id, right: Id) {
    let (l, r) = (borrowed(cx, tree, left), borrowed(cx, tree, right));
    if l.is_none() && r.is_none() || literal(cx, tree, left) || literal(cx, tree, right) {
        return;
    }
    let Some((name, compares)) = of(op) else { return };
    let Some(wanted) = operator_trait(cx, name) else { return };
    // In the implementation of the operator, a reference may be what makes it another one.
    let parent = cx.def(cx.def(cx.d).parent);
    if parent.kind == K::Impl && cx.low.c.implementation(cx.def(cx.d).parent).of.is_some_and(|(t, _)| t == wanted) {
        return;
    }
    let implements = |cx: &mut Cx, a: Ty, b: Ty| {
        let known = |cx: &Cx, t: Ty| !matches!(cx.kind(t), Kind::Error);
        known(cx, a) && known(cx, b) && cx.low.c.has_trait(wanted, &[a, b]) == Tri::Yes
    };
    let copy = |cx: &mut Cx, t: Ty| {
        let marker = cx.low.c.lang.copy;
        cx.low.c.has_trait(marker, &[t]) == Tri::Yes
    };
    let (text, notes): (&str, Vec<String>) = match (l, r) {
        (Some(x), Some(y)) => {
            let (a, b) = (ty(tree, x), ty(tree, y));
            let (ca, cb) = (copy(cx, a), copy(cx, b));
            if (compares || ca && cb) && implements(cx, a, b) {
                let (s, t) = (expr::snippet(cx, tree, x), expr::snippet(cx, tree, y));
                ("needlessly taken reference of both operands", vec![format!("help: use the values directly: `{s}`, `{t}`")])
            } else if ca && !cb && implements(cx, a, ty(tree, right)) {
                ("needlessly taken reference of left operand", vec![format!("help: use the left value directly: `{}`", expr::snippet(cx, tree, x))])
            } else if !ca && cb && implements(cx, ty(tree, left), b) {
                ("needlessly taken reference of right operand", vec![format!("help: use the right value directly: `{}`", expr::snippet(cx, tree, y))])
            } else {
                return;
            }
        }
        (Some(x), None) => {
            let a = ty(tree, x);
            if !(compares || copy(cx, a)) || !implements(cx, a, ty(tree, right)) {
                return;
            }
            ("needlessly taken reference of left operand", vec![format!("help: use the left value directly: `{}`", expr::snippet(cx, tree, x))])
        }
        (None, Some(y)) => {
            let b = ty(tree, y);
            if !(compares || copy(cx, b)) || !implements(cx, ty(tree, left), b) {
                return;
            }
            ("taken reference of right operand", vec![format!("help: use the right value directly: `{}`", expr::snippet(cx, tree, y))])
        }
        (None, None) => return,
    };
    cx.emit(&OP_REF, expr::at(tree, k), text, notes.into_iter().map(|n| (NOWHERE, n)).collect());
}

fn operator_trait(cx: &Cx, name: &str) -> Option<u32> {
    let lang = &cx.low.c.lang;
    Some(match name {
        "Add" => lang.add,
        "Sub" => lang.sub,
        "Mul" => lang.mul,
        "Div" => lang.div,
        "Rem" => lang.rem,
        "BitXor" => lang.bitxor,
        "BitAnd" => lang.bitand,
        "BitOr" => lang.bitor,
        "Shl" => lang.shl,
        "Shr" => lang.shr,
        "PartialEq" => lang.partial_eq,
        "PartialOrd" => lang.partial_ord,
        _ => return None,
    })
}
