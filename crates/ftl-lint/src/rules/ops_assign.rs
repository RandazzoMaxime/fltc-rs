//! Assignments that an operator does in one step, and sums that are not what they look like.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Stmt, Tree};
use ftl_types::ty::Kind;

use crate::expr::{self, symbol, ty, written};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static ASSIGN_OP: Lint = lint("clippy::assign_op_pattern", Group::Style);
static MISREFACTORED: Lint = lint("clippy::misrefactored_assign_op", Group::Suspicious);
static SELF_ASSIGNMENT: Lint = lint("clippy::self_assignment", Group::Correctness);
static FLOAT_ABS: Lint = lint("clippy::float_equality_without_abs", Group::Suspicious);
static MULTIPLE_OF: Lint = lint("clippy::manual_is_multiple_of", Group::Complexity);

pub static RULES: &[Rule] =
    &[Rule { lints: &[&ASSIGN_OP, &MISREFACTORED, &SELF_ASSIGNMENT, &FLOAT_ABS, &MULTIPLE_OF], pass: Pass::Body(assignments) }];

fn assignments(cx: &mut Cx, tree: &Tree) {
    for k in expr::walk(cx, tree).order {
        if let E::Assign(left, right) = tree.exprs[k as usize].e {
            if written(cx, tree, k) && expr::node(cx, tree, k) == K::Assign {
                assign(cx, tree, k, expr::unadjusted(tree, left), expr::unadjusted(tree, right));
            }
        } else if let Some((op, left, right)) = expr::assign_op(cx, tree, k) {
            misrefactored(cx, tree, k, op, left, right);
        } else if let Some((op, left, right)) = expr::binary(cx, tree, k)
            && written(cx, tree, k)
        {
            match op {
                K::Lt => without_abs(cx, tree, k, left, right),
                K::Gt => without_abs(cx, tree, k, right, left),
                _ => {}
            }
            if matches!(op, K::Eq | K::Ne | K::Gt | K::Lt) {
                multiple_of(cx, tree, k, op, left, right);
            }
        }
    }
}

/// The trait of the assignment with this operator.
fn assign_trait(cx: &Cx, op: K) -> u32 {
    let l = &cx.low.c.lang;
    match op {
        K::Add => l.add_assign,
        K::Sub => l.sub_assign,
        K::Mul => l.mul_assign,
        K::Div => l.div_assign,
        K::Rem => l.rem_assign,
        K::BitXor => l.bitxor_assign,
        K::BitAnd => l.bitand_assign,
        K::BitOr => l.bitor_assign,
        K::Shl => l.shl_assign,
        K::Shr => l.shr_assign,
        _ => 0,
    }
}

/// Whether the current definition is a method of an impl of this trait.
fn in_impl_of(cx: &mut Cx, of: u32) -> bool {
    let parent = cx.def(cx.d).parent;
    cx.def(parent).kind == K::Impl && cx.low.c.implementation(parent).of.as_ref().is_some_and(|o| o.0 == of)
}

fn primitive(cx: &Cx, t: ftl_types::ty::Ty) -> bool {
    matches!(cx.kind(t), Kind::Prim(_))
}

fn occurrences(cx: &mut Cx, tree: &Tree, x: Id, what: Id) -> usize {
    if expr::same(cx, tree, x, what) {
        return 1;
    }
    let mut below = vec![];
    expr::each_child(cx, tree, x, &mut |y| below.push(y));
    below.into_iter().map(|y| occurrences(cx, tree, y, what)).sum()
}

fn has_index(cx: &Cx, tree: &Tree, x: Id) -> bool {
    if matches!(tree.exprs[x as usize].e, E::OverIndex(..) | E::OverDeref(_)) {
        return true;
    }
    let mut found = false;
    expr::each_child(cx, tree, x, &mut |y| found |= has_index(cx, tree, y));
    found
}

fn assign(cx: &mut Cx, tree: &Tree, k: Id, left: Id, right: Id) {
    if expr::same(cx, tree, left, right) {
        let (l, r) = (expr::snippet(cx, tree, left), expr::snippet(cx, tree, right));
        cx.emit(&SELF_ASSIGNMENT, expr::at(tree, k), format!("self-assignment of `{r}` to `{l}`"), vec![]);
        return;
    }
    let Some((op, a, b)) = expr::binary(cx, tree, right) else { return };
    let trait_ = assign_trait(cx, op);
    if trait_ == 0 || occurrences(cx, tree, right, left) != 1 {
        return;
    }
    let (first, second) = (expr::same(cx, tree, left, a), expr::same(cx, tree, left, b));
    let commutative = matches!(op, K::Add | K::Mul | K::BitXor | K::BitAnd | K::BitOr);
    let other = if first {
        b
    } else if second && commutative && primitive(cx, ty(tree, left)) {
        a
    } else {
        return;
    };
    let (t, u) = (ty(tree, left), ty(tree, other));
    if !(primitive(cx, t) && primitive(cx, u)) && (expr::in_const(cx) || has_index(cx, tree, left)) {
        return;
    }
    if in_impl_of(cx, trait_) || cx.low.c.has_trait(trait_, &[t, u]) != ftl_types::infer::Tri::Yes {
        return;
    }
    let help = format!("help: replace it with: `{} {}= {}`", expr::snippet(cx, tree, left), symbol(op), expr::snippet(cx, tree, other));
    cx.emit(&ASSIGN_OP, expr::at(tree, k), "manual implementation of an assign operation", vec![(NOWHERE, help)]);
}

fn misrefactored(cx: &mut Cx, tree: &Tree, k: Id, op: K, left: Id, right: Id) {
    let Some((inner, a, b)) = expr::binary(cx, tree, right) else { return };
    if inner != op || !written(cx, tree, k) {
        return;
    }
    let commutative = matches!(op, K::Add | K::Mul | K::And | K::LogicOr | K::BitXor | K::BitAnd | K::BitOr);
    if expr::same(cx, tree, left, a) || commutative && expr::same(cx, tree, left, b) {
        cx.emit(&MISREFACTORED, expr::at(tree, k), "variable appears on both sides of an assignment operation", vec![]);
    }
}

fn without_abs(cx: &mut Cx, tree: &Tree, k: Id, left: Id, right: Id) {
    let Some((K::Sub, a, b)) = expr::binary(cx, tree, left) else { return };
    let E::Const(d, _) = tree.exprs[right as usize].e else { return };
    if cx.name(d) != "EPSILON" || cx.crate_of(d) != "core" || !expr::is_float(cx, ty(tree, a)) || !expr::is_float(cx, ty(tree, b)) {
        return;
    }
    let help = format!("help: add `.abs()`: `({} - {}).abs()`", expr::snippet(cx, tree, a), expr::snippet(cx, tree, b));
    cx.emit(&FLOAT_ABS, expr::at(tree, k), "float equality check without `.abs()`", vec![(NOWHERE, help)]);
}

fn multiple_of(cx: &mut Cx, tree: &Tree, k: Id, op: K, left: Id, right: Id) {
    let rem = |cx: &Cx, x: Id| expr::node(cx, tree, x) == K::Rem;
    let operand = if matches!(op, K::Eq | K::Ne | K::Gt) && rem(cx, left) && expr::int(cx, tree, right) == Some(0) {
        left
    } else if matches!(op, K::Eq | K::Ne | K::Lt) && rem(cx, right) && expr::int(cx, tree, left) == Some(0) {
        right
    } else {
        return;
    };
    let Some((K::Rem, a, b)) = expr::binary(cx, tree, operand) else { return };
    let unsigned = |cx: &Cx, x: Id| expr::prim_name(cx, cx.peel(ty(tree, x))).is_some_and(|n| n.starts_with('u'));
    if !unsigned(cx, a) || !unsigned(cx, b) || expr::node(cx, tree, b) == K::Literal || expr::node(cx, tree, a) == K::Literal {
        return;
    }
    if !cx.msrv_is(1, 89) || !certain(cx, tree, a, 0) {
        return;
    }
    let not = if op == K::Eq { "" } else { "!" };
    let help = format!("help: replace with: `{not}{}.is_multiple_of({})`", expr::snippet(cx, tree, a), expr::snippet(cx, tree, b));
    cx.emit(&MULTIPLE_OF, expr::at(tree, k), "manual implementation of `.is_multiple_of()`", vec![(NOWHERE, help)]);
}

/// Whether the type of a value is known from what it is made of, without what is around it. A method cannot
/// be called on what is not, so clippy does not suggest one.
fn certain(cx: &mut Cx, tree: &Tree, x: Id, depth: u32) -> bool {
    if depth > 6 {
        return false;
    }
    let x = expr::unadjusted(tree, x);
    match tree.exprs[x as usize].e {
        E::Local(local) => {
            if tree.params.iter().any(|p| matches!(tree.pats[p.0 as usize].p, ftl_types::tree::P::Bind(l, ..) if l == local)) {
                return true;
            }
            let binding = tree.exprs.iter().find_map(|y| {
                let E::Block(ref stmts, _) = y.e else { return None };
                stmts.iter().find_map(|s| match s {
                    Stmt::Let(p, v, _) if matches!(tree.pats[*p as usize].p, ftl_types::tree::P::Bind(l, ..) if l == local) => Some((*p, *v)),
                    _ => None,
                })
            });
            let Some((p, value)) = binding else { return false };
            tree.typed_lets.contains(&p) || value.is_some_and(|v| certain(cx, tree, v, depth + 1))
        }
        E::Int(_) => expr::snippet(cx, tree, x).contains(['u', 'i']),
        E::Const(..) | E::Static(_) | E::Param(_) | E::Cast(_) => true,
        E::Field(y, _) | E::Index(y, _) | E::OverIndex(y, _) | E::Neg(y) | E::Not(y) => certain(cx, tree, y, depth + 1),
        E::Bin(_, a, b) => certain(cx, tree, a, depth + 1) || certain(cx, tree, b, depth + 1),
        E::Call(f, ref args) => {
            let Some(d) = cx.called(tree, f) else { return false };
            if matches!(cx.name(d), "into" | "parse" | "collect" | "sum" | "product" | "try_into" | "from" | "default" | "try_from") {
                return false;
            }
            expr::node(cx, tree, x) != K::Method || args.first().is_some_and(|&r| certain(cx, tree, r, depth + 1))
        }
        _ => false,
    }
}
