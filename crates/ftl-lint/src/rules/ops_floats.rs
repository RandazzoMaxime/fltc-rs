//! Comparisons of floats, `%` across signs, and `&` where `&&` is meant.

use ftl_syntax::Kind as K;
use ftl_types::tree::{By, E, Id, P, Tree};
use ftl_types::ty::Kind;

use crate::expr::{self, ty, written};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static FLOAT_CMP: Lint = lint("clippy::float_cmp", Group::Pedantic);
static FLOAT_CMP_CONST: Lint = lint("clippy::float_cmp_const", Group::Restriction);
static MODULO: Lint = lint("clippy::modulo_arithmetic", Group::Restriction);
static REMAINDER: Lint = lint("clippy::integer_division_remainder_used", Group::Restriction);
static BITWISE: Lint = lint("clippy::needless_bitwise_bool", Group::Pedantic);
static WHILE_FLOAT: Lint = lint("clippy::while_float", Group::Nursery);

pub static RULES: &[Rule] = &[Rule { lints: &[&FLOAT_CMP, &FLOAT_CMP_CONST, &MODULO, &REMAINDER, &BITWISE, &WHILE_FLOAT], pass: Pass::Body(operators) }];

fn operators(cx: &mut Cx, tree: &Tree) {
    let walk = expr::walk(cx, tree);
    for &k in &walk.order {
        if let E::While(_, condition, _) = tree.exprs[k as usize].e
            && let Some((_, a, b)) = expr::binary(cx, tree, condition)
            && expr::is_float(cx, ty(tree, a))
            && expr::is_float(cx, ty(tree, b))
            && written(cx, tree, condition)
        {
            cx.emit(&WHILE_FLOAT, expr::at(tree, condition), "while condition comparing floats", vec![]);
        }
        if let Some((K::Rem, a, b)) = expr::assign_op(cx, tree, k)
            && written(cx, tree, k)
        {
            modulo(cx, tree, k, a, b);
        }
        let Some((op, a, b)) = expr::binary(cx, tree, k) else { continue };
        if !written(cx, tree, k) {
            continue;
        }
        match op {
            K::Eq | K::Ne => float_cmp(cx, tree, k, op, a, b),
            K::Div | K::Rem => {
                let (x, y) = (cx.peel(ty(tree, a)), cx.peel(ty(tree, b)));
                if expr::is_integer(cx, x) && expr::is_integer(cx, y) {
                    let text = format!("use of `{}` has been disallowed in this context", expr::symbol(op));
                    cx.emit(&REMAINDER, expr::at(tree, k), text, vec![]);
                }
                if op == K::Rem {
                    let zero_compared = walk.parent(k).is_some_and(|p| {
                        expr::binary(cx, tree, p).is_some_and(|(o, a, b)| matches!(o, K::Eq | K::Ne) && (expr::int(cx, tree, a) == Some(0) || expr::int(cx, tree, b) == Some(0)))
                    });
                    if !zero_compared {
                        modulo(cx, tree, k, a, b);
                    }
                }
            }
            K::BitAnd | K::BitOr => bitwise(cx, tree, k, op, a, b),
            _ => {}
        }
    }
}

/// The float type of a value, of references to it or of an array of it.
fn floats(cx: &Cx, tree: &Tree, x: Id) -> Option<bool> {
    let t = cx.peel(ty(tree, x));
    match cx.kind(t) {
        Kind::Array(e, _) => expr::is_float(cx, e).then_some(true),
        _ => expr::is_float(cx, t).then_some(false),
    }
}

/// A float, or an array of them, that is known when the program is built, and whether a constant gave it.
fn number(cx: &mut Cx, tree: &Tree, x: Id, depth: u32) -> Option<(Vec<f64>, bool)> {
    if depth > 8 {
        return None;
    }
    let x = expr::unadjusted(tree, x);
    match tree.exprs[x as usize].e {
        E::Float(_) => match expr::constant(cx, tree, x)? {
            expr::Value::Float(v) => Some((vec![v], false)),
            _ => None,
        },
        E::Neg(y) => number(cx, tree, y, depth + 1).map(|(v, c)| (v.into_iter().map(|v| -v).collect(), c)),
        E::Ref(_, y) => number(cx, tree, y, depth + 1),
        E::Block(ref stmts, Some(y)) if stmts.is_empty() => number(cx, tree, y, depth + 1),
        E::Array(ref l) => {
            let mut all = (Vec::new(), false);
            for y in l.iter().copied() {
                let (v, c) = number(cx, tree, y, depth + 1)?;
                all.0.extend(v);
                all.1 |= c;
            }
            Some(all)
        }
        // Any element of an array of zeros is zero.
        E::Index(array, _) => {
            let (v, c) = number(cx, tree, array, depth + 1)?;
            v.iter().all(|&v| v == 0.0).then(|| (vec![0.0], c))
        }
        E::Bin(op, a, b) => {
            let ((a, c), (b, d)) = (number(cx, tree, a, depth + 1)?, number(cx, tree, b, depth + 1)?);
            let (&[a], &[b]) = (&a[..], &b[..]) else { return None };
            let v = match op {
                K::Add => a + b,
                K::Sub => a - b,
                K::Mul => a * b,
                K::Div => a / b,
                _ => return None,
            };
            Some((vec![v], c || d))
        }
        E::Local(l) => {
            let (pattern, value) = expr::let_of(tree, l)?;
            if !matches!(tree.pats[pattern as usize].p, P::Bind(_, By::Value, None)) || expr::changes(cx, tree, tree.root, l) {
                return None;
            }
            number(cx, tree, value?, depth + 1)
        }
        E::Const(d, _) if cx.crate_of(d) == "core" => match cx.name(d) {
            "INFINITY" | "NEG_INFINITY" => Some((vec![f64::INFINITY], true)),
            _ => None,
        },
        E::Const(d, _) if cx.def(d).krate == cx.krate() && cx.def(d).kind == K::Const => {
            let inner = cx.low.c.tree(d);
            if !inner.problems.is_empty() || inner.spans.len() != inner.exprs.len() {
                return None;
            }
            number(cx, &inner, inner.root, depth + 1).map(|v| (v.0, true))
        }
        _ => None,
    }
}

fn is_signum(cx: &Cx, tree: &Tree, x: Id) -> bool {
    let x = expr::unadjusted(tree, x);
    match tree.exprs[x as usize].e {
        E::Neg(y) => is_signum(cx, tree, y),
        _ => expr::snippet(cx, tree, x).ends_with(".signum()"),
    }
}

fn float_cmp(cx: &mut Cx, tree: &Tree, k: Id, op: K, a: Id, b: Id) {
    let Some(array) = floats(cx, tree, a) else { return };
    let mut constant = false;
    for x in [a, b] {
        let named = matches!(tree.exprs[expr::unadjusted(tree, x) as usize].e, E::Const(..));
        match number(cx, tree, x, 0) {
            // Zero and the infinities compare exactly.
            Some((v, _)) if v.iter().all(|&v| v == 0.0 || v.is_infinite()) => return,
            Some((_, c)) => constant |= c,
            None => constant |= named,
        }
    }
    if is_signum(cx, tree, a) && is_signum(cx, tree, b) {
        return;
    }
    let name = cx.name(cx.d);
    if matches!(name, "eq" | "ne" | "is_nan") || name.starts_with("eq_") || name.ends_with("_eq") {
        return;
    }
    let many = if array { " arrays" } else { "" };
    if constant {
        let text = format!("strict comparison of `f32` or `f64` constant{many}");
        cx.emit(&FLOAT_CMP_CONST, expr::at(tree, k), text, vec![]);
    } else {
        let sign = if op == K::Eq { '<' } else { '>' };
        let (x, y) = (expr::snippet(cx, tree, a), expr::snippet(cx, tree, b));
        let help = (!array).then(|| (NOWHERE, format!("help: consider comparing them within some margin of error: `({x} - {y}).abs() {sign} error_margin`")));
        cx.emit(&FLOAT_CMP, expr::at(tree, k), format!("strict comparison of `f32` or `f64`{many}"), help.into_iter().collect());
    }
}

fn modulo(cx: &mut Cx, tree: &Tree, k: Id, a: Id, b: Id) {
    let t = ty(tree, a);
    let integral = expr::is_integer(cx, t);
    if !integral && !expr::is_float(cx, t) {
        return;
    }
    let note = "note: double check for expected result especially when interoperating with different languages";
    let mut notes = vec![(NOWHERE, note.to_string())];
    if integral {
        notes.push((NOWHERE, "note: or consider using `rem_euclid` or similar function".to_string()));
    }
    let value = |cx: &mut Cx, x: Id| {
        if integral {
            expr::int(cx, tree, x).map(|v| (v < 0, v.to_string()))
        } else {
            number(cx, tree, x, 0).and_then(|v| v.0.first().map(|&v| (v < 0.0, format!("{v:.3}"))))
        }
    };
    match (value(cx, a), value(cx, b)) {
        (Some(x), Some(y)) => {
            if x.0 != y.0 {
                let text = format!("you are using modulo operator on constants with different signs: `{} % {}`", x.1, y.1);
                cx.emit(&MODULO, expr::at(tree, k), text, notes);
            }
        }
        _ => {
            if expr::is_signed(cx, t) || expr::is_float(cx, t) {
                cx.emit(&MODULO, expr::at(tree, k), "you are using modulo operator on types that might have different signs", notes);
            }
        }
    }
}

fn bitwise(cx: &mut Cx, tree: &Tree, k: Id, op: K, a: Id, b: Id) {
    let lazy = if op == K::BitAnd { "&&" } else { "||" };
    let right = expr::unadjusted(tree, b);
    // Only an operator: a call may do something that would be lost by not running it.
    if !matches!(expr::node(cx, tree, right), K::Eq | K::Ne | K::Lt | K::Le | K::Gt | K::Ge | K::And | K::LogicOr | K::Not | K::Neg)
        || cx.low.c.show(ty(tree, k)) != "bool"
    {
        return;
    }
    let calls = expr::subtree(cx, tree, right)
        .into_iter()
        .any(|x| matches!(tree.exprs[x as usize].e, E::Call(..) | E::CallTrait(..) | E::Assign(..) | E::AssignOp(..)));
    if calls {
        return;
    }
    let help = format!("help: try: `{} {lazy} {}`", expr::snippet(cx, tree, a), expr::snippet(cx, tree, b));
    cx.emit(&BITWISE, expr::at(tree, k), "use of bitwise operator instead of lazy operator between booleans", vec![(NOWHERE, help)]);
}
