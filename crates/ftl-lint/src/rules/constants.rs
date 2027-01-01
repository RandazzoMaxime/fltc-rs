//! `approx_constant`, `assertions_on_constants`, `implicit_saturating_sub`, `inverted_saturating_sub` and
//! `manual_rem_euclid`: numbers and conditions that the library has a name for.

use std::f64::consts as c;

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Stmt, Tree};
use ftl_types::ty::Kind;

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, help, lint};

static APPROX: Lint = lint("clippy::approx_constant", Group::Correctness);
static ASSERTION: Lint = lint("clippy::assertions_on_constants", Group::Style);
static SATURATING: Lint = lint("clippy::implicit_saturating_sub", Group::Style);
static INVERTED: Lint = lint("clippy::inverted_saturating_sub", Group::Correctness);
static REM_EUCLID: Lint = lint("clippy::manual_rem_euclid", Group::Complexity);

pub static RULES: &[Rule] = &[Rule { lints: &[&APPROX, &ASSERTION, &SATURATING, &INVERTED, &REM_EUCLID], pass: Pass::Body(constants) }];

/// Each constant, how many characters of it say that it is meant, and since when it is there.
const KNOWN: [(f64, &str, usize, u32); 19] = [
    (c::E, "E", 4, 0),
    (c::FRAC_1_PI, "FRAC_1_PI", 4, 0),
    (c::FRAC_1_SQRT_2, "FRAC_1_SQRT_2", 5, 0),
    (c::FRAC_2_PI, "FRAC_2_PI", 5, 0),
    (c::FRAC_2_SQRT_PI, "FRAC_2_SQRT_PI", 5, 0),
    (c::FRAC_PI_2, "FRAC_PI_2", 5, 0),
    (c::FRAC_PI_3, "FRAC_PI_3", 5, 0),
    (c::FRAC_PI_4, "FRAC_PI_4", 5, 0),
    (c::FRAC_PI_6, "FRAC_PI_6", 5, 0),
    (c::FRAC_PI_8, "FRAC_PI_8", 5, 0),
    (c::LN_2, "LN_2", 5, 0),
    (c::LN_10, "LN_10", 5, 0),
    (c::LOG2_10, "LOG2_10", 5, 43),
    (c::LOG2_E, "LOG2_E", 5, 0),
    (c::LOG10_2, "LOG10_2", 5, 43),
    (c::LOG10_E, "LOG10_E", 5, 0),
    (c::PI, "PI", 3, 0),
    (c::SQRT_2, "SQRT_2", 5, 0),
    (c::TAU, "TAU", 3, 47),
];

fn constants(cx: &mut Cx, tree: &Tree) {
    for k in 0..tree.exprs.len() as Id {
        match &tree.exprs[k as usize].e {
            E::Float(_) => approx(cx, tree, k),
            &E::If(cond, then, other) => {
                assertion(cx, tree, k, cond);
                saturating(cx, tree, k, cond, then, other);
            }
            &E::Bin(K::Rem, sum, n) => rem_euclid(cx, tree, k, sum, n),
            _ => {}
        }
    }
}

fn approx(cx: &mut Cx, tree: &Tree, k: Id) {
    let Some(at) = help::at(cx, tree, k) else { return };
    if help::node_kind(cx, tree, k) != K::Literal {
        return;
    }
    let text = help::snippet(cx, at).replace('_', "");
    let (value, module) = match ["f16", "f32", "f64", "f128"].into_iter().find(|s| text.ends_with(s)) {
        Some(suffix) => (&text[..text.len() - suffix.len()], suffix),
        None => (&text[..], "f{32, 64}"),
    };
    let Ok(parsed) = value.parse::<f64>() else { return };
    let digits = value.find('.').map_or(0, |i| value.len() - i - 1);
    for (constant, name, needed, since) in KNOWN {
        let close = value.len() > needed
            && (parsed.to_string().len() > needed && constant.to_string().starts_with(&parsed.to_string())
                || value == format!("{constant:0len$.digits$}", len = value.len()));
        if close && (since == 0 || help::msrv(cx, 1, since)) {
            let notes = vec![(NOWHERE, "help: consider using the constant directly".into())];
            cx.emit(&APPROX, at, format!("approximate value of `{module}::consts::{name}` found"), notes);
            return;
        }
    }
}

/// Whether the value is known without the program: `Some(true)` if a named constant is in it.
fn evaluable(cx: &Cx, tree: &Tree, x: Id) -> Option<bool> {
    match &tree.exprs[x as usize].e {
        E::Int(_) | E::Float(_) | E::Str(_) => Some(false),
        E::Const(d, args) => {
            let parent = cx.def(cx.def(*d).parent).kind;
            (parent != K::Trait && cx.low.c.t.get(*args).is_empty()).then_some(true)
        }
        E::Neg(y) | E::Not(y) | E::Cast(y) => evaluable(cx, tree, *y),
        E::Bin(_, a, b) | E::And(a, b) | E::Or(a, b) => Some(evaluable(cx, tree, *a)? | evaluable(cx, tree, *b)?),
        E::Block(stmts, Some(end)) if stmts.is_empty() => evaluable(cx, tree, *end),
        _ => None,
    }
}

/// The `if !condition { panic }` of `assert!`.
fn assertion(cx: &mut Cx, tree: &Tree, k: Id, cond: Id) {
    let (a, node) = tree.spans[k as usize];
    let call = if cx.ast(a).nodes[node as usize].kind == K::MacroCall {
        (a, node)
    } else {
        match help::from_call(cx, a, "debug_assert").or_else(|| help::from_call(cx, a, "assert")) {
            Some(call) => call,
            None => return,
        }
    };
    // In a macro of the program, it is not for who reads the assertion to change.
    if cx.from_macro(call.0) {
        return;
    }
    let text = help::call_text(cx, call);
    let debug = text.starts_with("debug_assert!");
    if !debug && !text.starts_with("assert!") {
        return;
    }
    let cond = match tree.exprs[cond as usize].e {
        E::Not(c) if help::node_kind(cx, tree, cond) != K::Not => c,
        _ => cond,
    };
    // Of `debug_assert!`, only whether debug assertions are on may be seen.
    if debug && help::node_kind(cx, tree, cond) == K::MacroCall {
        return;
    }
    // What the macro itself asks, such as whether debug assertions are on, is not written.
    let (ca, cnode) = tree.spans[cond as usize];
    if cx.ast(ca).nodes[cnode as usize].kind == K::MacroCall && help::call_text(cx, (ca, cnode)).starts_with("cfg!") {
        return;
    }
    let Some(named) = evaluable(cx, tree, cond) else { return };
    let literal = help::bool_lit(tree, cond);
    if debug && literal == Some(false) {
        return;
    }
    let (text, advice) = if named {
        if help::const_context(cx) || !help::msrv(cx, 1, 79) {
            return;
        }
        ("this assertion has a constant value", "consider moving this into a const block: `const { assert!(..) }`")
    } else if literal.or_else(|| compared(tree, cond)) == Some(true) {
        ("this assertion is always `true`", "remove the assertion")
    } else if literal.or_else(|| compared(tree, cond)) == Some(false) {
        ("this assertion is always `false`", "replace this with `panic!()` or `unreachable!()`")
    } else {
        return;
    };
    cx.emit(&ASSERTION, call, text, vec![(NOWHERE, format!("help: {advice}"))]);
}

/// The value of a comparison of two numbers.
fn compared(tree: &Tree, x: Id) -> Option<bool> {
    match tree.exprs[x as usize].e {
        E::Not(y) => compared(tree, y).map(|v| !v),
        E::Bin(op, a, b) => {
            let (a, b) = (help::int(tree, a)?, help::int(tree, b)?);
            Some(match op {
                K::Eq => a == b,
                K::Ne => a != b,
                K::Lt => a < b,
                K::Gt => a > b,
                K::Le => a <= b,
                K::Ge => a >= b,
                _ => return None,
            })
        }
        _ => help::bool_lit(tree, x),
    }
}

/// What a block with one statement or a value does.
fn only(tree: &Tree, x: Id) -> Id {
    match &tree.exprs[x as usize].e {
        E::Block(stmts, None) => match stmts[..] {
            [Stmt::Expr(y)] => only(tree, y),
            _ => x,
        },
        E::Block(stmts, Some(end)) if stmts.is_empty() => only(tree, *end),
        _ => x,
    }
}

fn saturating(cx: &mut Cx, tree: &Tree, k: Id, cond: Id, then: Id, other: Option<Id>) {
    let E::Bin(op, left, right) = tree.exprs[cond as usize].e else { return };
    if !matches!(op, K::Ne | K::Gt | K::Lt | K::Ge | K::Le) {
        return;
    }
    let Some(at) = help::at(cx, tree, k) else { return };
    if help::const_context(cx) && !help::msrv(cx, 1, 47) {
        return;
    }
    let kind = cx.kind(tree.exprs[left as usize].ty);
    let unsigned = matches!(kind, Kind::Prim(9..=14));
    let Some(other) = other else {
        // `if a > 0 { a -= 1; }`
        let body = only(tree, then);
        let one = |x: Id| help::int(tree, x) == Some(1);
        let target = match tree.exprs[body as usize].e {
            E::AssignOp(_, t, v) if one(v) => {
                let (a, node) = tree.spans[body as usize];
                let ast = cx.ast(a);
                if ast.tokens.kind[ast.nodes[node as usize].tok as usize] != b'-' {
                    return;
                }
                t
            }
            E::Assign(t, v) if matches!(tree.exprs[v as usize].e, E::Bin(K::Sub, l, r) if help::same(tree, l, t) && one(r)) => t,
            _ => return,
        };
        if !matches!(tree.exprs[target as usize].e, E::Local(_)) || !matches!(kind, Kind::Prim(3..=14)) {
            return;
        }
        let bound = if help::same(tree, left, target) && matches!(op, K::Gt | K::Ne) {
            right
        } else if help::same(tree, right, target) && matches!(op, K::Lt | K::Ne) {
            left
        } else {
            return;
        };
        let least = match &tree.exprs[bound as usize].e {
            E::Int(n) => n.get() == 0 && unsigned,
            E::Const(d, _) => cx.name(*d) == "MIN" && cx.crate_of(*d) == "core",
            E::Call(f, args) => args.is_empty() && cx.called(tree, *f).is_some_and(|d| cx.name(d) == "min_value" && cx.crate_of(d) == "core"),
            _ => false,
        };
        if least {
            cx.emit(&SATURATING, at, "implicitly performing saturating subtraction", vec![(NOWHERE, "help: try `saturating_sub`".into())]);
        }
        return;
    };
    let (mut big, mut little) = match op {
        K::Gt | K::Ge => (left, right),
        K::Lt | K::Le => (right, left),
        _ => return,
    };
    let effects = |x: Id| help::any(cx, tree, x, &mut |y| matches!(tree.exprs[y as usize].e, E::Call(..) | E::CallTrait(..)));
    if !unsigned || effects(big) || effects(little) {
        return;
    }
    let (mut yes, mut no) = (help::peel_block(tree, then), help::peel_block(tree, other));
    let zero = |x: Id| help::int(tree, x) == Some(0);
    if zero(yes) {
        if zero(no) {
            return;
        }
        (big, little, yes, no) = (little, big, no, yes);
    }
    let E::Bin(K::Sub, l, r) = tree.exprs[yes as usize].e else { return };
    if !zero(no) {
        return;
    }
    if help::same(tree, l, big) && help::same(tree, r, little) {
        cx.emit(&SATURATING, at, "manual arithmetic check found", vec![(NOWHERE, "help: replace it with `saturating_sub`".into())]);
    } else if help::same(tree, l, little)
        && help::same(tree, r, big)
        && let Some(cond_at) = help::at(cx, tree, cond)
    {
        cx.emit(&INVERTED, cond_at, "inverted arithmetic check before subtraction", vec![(NOWHERE, "help: try replacing it".into())]);
    }
}

/// `((x % 4) + 4) % 4`.
fn rem_euclid(cx: &mut Cx, tree: &Tree, k: Id, sum: Id, n: Id) {
    let Some(value) = help::int(tree, n) else { return };
    let E::Bin(K::Add, a, b) = tree.exprs[sum as usize].e else { return };
    let same = |x: Id| help::int(tree, x) == Some(value) && help::at(cx, tree, x).is_some();
    let rest = if same(b) { a } else if same(a) { b } else { return };
    let E::Bin(K::Rem, x, m) = tree.exprs[rest as usize].e else { return };
    if !same(m) || !matches!(tree.exprs[x as usize].e, E::Local(_)) || !matches!(cx.kind(tree.exprs[x as usize].ty), Kind::Prim(3..=8)) {
        return;
    }
    if help::msrv(cx, 1, 38)
        && (!help::const_context(cx) || help::msrv(cx, 1, 52))
        && let Some(at) = help::at(cx, tree, k)
    {
        cx.emit(&REM_EUCLID, at, "manual `rem_euclid` implementation", vec![(NOWHERE, "help: consider using `rem_euclid`".into())]);
    }
}
