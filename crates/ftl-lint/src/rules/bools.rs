//! `bool_comparison`, `bool_assert_comparison` and `bool_to_int_with_if`.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty;

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, help, lint};

static COMPARISON: Lint = lint("clippy::bool_comparison", Group::Complexity);
static ASSERT: Lint = lint("clippy::bool_assert_comparison", Group::Style);
static TO_INT: Lint = lint("clippy::bool_to_int_with_if", Group::Pedantic);

pub static RULES: &[Rule] = &[Rule { lints: &[&COMPARISON, &ASSERT, &TO_INT], pass: Pass::Body(bools) }];

/// A `true` or `false` that was written.
fn literal(cx: &Cx, tree: &Tree, x: Id) -> Option<bool> {
    let x = help::peel_block(tree, x);
    help::at(cx, tree, x)?;
    help::bool_lit(tree, x)
}

fn bools(cx: &mut Cx, tree: &Tree) {
    for k in 0..tree.exprs.len() as Id {
        match &tree.exprs[k as usize].e {
            &E::Bin(op, l, r) if matches!(op, K::Eq | K::Ne | K::Lt | K::Gt) => comparison(cx, tree, k, op, l, r),
            E::Tuple(both) if both.len() == 2 => assertion(cx, tree, k, both[0], both[1]),
            &E::If(c, then, Some(other)) => {
                let Some(at) = help::at(cx, tree, k) else { continue };
                let block = tree.exprs.iter().any(|x| matches!(x.e, E::Ahead(y) if help::any(cx, tree, y, &mut |z| z == k)));
                if block || tree.number & ftl_types::tree::ANON != 0 || help::any(cx, tree, c, &mut |x| matches!(tree.exprs[x as usize].e, E::Let(..))) || matches!(tree.exprs[other as usize].e, E::If(..)) || help::const_context(cx) {
                    continue;
                }
                let value = |x: Id| match &tree.exprs[x as usize].e {
                    E::Block(stmts, Some(end)) if stmts.is_empty() && help::at(cx, tree, *end).is_some() && help::node_kind(cx, tree, *end) == K::Literal => {
                        help::int(tree, *end).filter(|&n| n < 2)
                    }
                    _ => None,
                };
                if let (Some(a), Some(b)) = (value(then), value(other))
                    && a != b
                {
                    cx.emit(&TO_INT, at, "boolean to int conversion using if", vec![(NOWHERE, "help: replace with from".into())]);
                }
            }
            _ => {}
        }
    }
}

fn comparison(cx: &mut Cx, tree: &Tree, k: Id, op: K, l: Id, r: Id) {
    let Some(at) = help::at(cx, tree, k) else { return };
    if tree.exprs[l as usize].ty != ty::BOOL || tree.exprs[r as usize].ty != ty::BOOL {
        return;
    }
    // A `cfg!` is not a literal that was written.
    if [l, r].iter().any(|&x| help::bool_lit(tree, x).is_some() && (help::at(cx, tree, x).is_none() || help::node_kind(cx, tree, x) != K::Literal)) {
        return;
    }
    let (left, right) = (literal(cx, tree, l), literal(cx, tree, r));
    let (first, value) = match (left, right) {
        (Some(v), None) => (true, Some(v)),
        (None, Some(v)) => (false, Some(v)),
        (None, None) => (false, None),
        _ => return,
    };
    let text = match (op, value) {
        (K::Eq, Some(true)) => "equality checks against true are unnecessary",
        (K::Eq, Some(false)) => "equality checks against false can be replaced by a negation",
        (K::Ne, Some(true)) => "inequality checks against true can be replaced by a negation",
        (K::Ne, Some(false)) => "inequality checks against false are unnecessary",
        (K::Lt, Some(true)) if !first => "less than comparison against true can be replaced by a negation",
        (K::Lt, Some(false)) if first => "greater than checks against false are unnecessary",
        (K::Gt, Some(true)) if first => "less than comparison against true can be replaced by a negation",
        (K::Gt, Some(false)) if !first => "greater than checks against false are unnecessary",
        (K::Lt | K::Gt, None) => "order comparisons between booleans can be simplified",
        _ => return,
    };
    cx.emit(&COMPARISON, at, text, vec![(NOWHERE, "help: try".into())]);
}

/// The `match (&left, &right)` of `assert_eq!` and its kind.
fn assertion(cx: &mut Cx, tree: &Tree, k: Id, l: Id, r: Id) {
    let a = tree.spans[k as usize].0;
    if !cx.from_macro(a) {
        return;
    }
    let (E::Ref(false, l), E::Ref(false, r)) = (&tree.exprs[l as usize].e, &tree.exprs[r as usize].e) else { return };
    let (l, r) = (*l, *r);
    let found = ["assert_eq", "assert_ne", "debug_assert_eq", "debug_assert_ne"].into_iter().find_map(|name| help::from_call(cx, a, name).map(|call| (call, name)));
    let Some((call, name)) = found else { return };
    let literal = |x: Id| help::bool_lit(tree, x);
    let other = match (literal(l), literal(r)) {
        (Some(_), None) => r,
        (None, Some(_)) => l,
        _ => return,
    };
    if tree.exprs[other as usize].ty != ty::BOOL {
        return;
    }
    let notes = vec![(NOWHERE, format!("help: replace it with `{}!(..)`", &name[..name.len() - 3]))];
    cx.emit(&ASSERT, call, format!("used `{name}!` with a literal bool"), notes);
}
