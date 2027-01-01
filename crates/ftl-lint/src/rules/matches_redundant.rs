//! A pattern that only asks which variant it is, which a method says.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, P, Pid, Tree};

use crate::expr;
use crate::{Cx, Group, Lint, MethodOf, NOWHERE, Pass, Rule, lint, syntax};

static REDUNDANT: Lint = lint("clippy::redundant_pattern_matching", Group::Style);

pub static RULES: &[Rule] = &[Rule { lints: &[&REDUNDANT], pass: Pass::Body(redundant) }];

fn redundant(cx: &mut Cx, tree: &Tree) {
    for k in expr::walk(cx, tree).order {
        match tree.exprs[k as usize].e {
            E::Let(pattern, value) => if_let(cx, tree, k, pattern, value),
            E::Match(value, ref arms) => {
                let arms = arms.to_vec();
                let (a, node) = expr::at(tree, k);
                if cx.from_macro(a) {
                    matches_macro(cx, tree, k);
                    continue;
                }
                match cx.ast(a).nodes[node as usize].kind {
                    K::Match => two_arms(cx, tree, k, &arms),
                    // `if let` and `while let` may be lowered to a `match`.
                    K::If | K::While => {
                        if let Some(&(pattern, _, _)) = arms.first() {
                            if_let(cx, tree, k, pattern, value);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

/// The method that says whether a value is of the variant, and the one for the opposite.
fn variant(cx: &mut Cx, tree: &Tree, p: Pid) -> Option<(&'static str, &'static str)> {
    let P::Adt(d, ref fields) = tree.pats[expr::without_deref(tree, p) as usize].p else { return None };
    if !fields.iter().all(|f| matches!(tree.pats[f.1 as usize].p, P::Wild)) || !matches!(cx.crate_of(d), "core" | "std") || cx.def(d).kind != K::Variant {
        return None;
    }
    let of = cx.name(cx.def(d).parent);
    Some(match (of, cx.name(d)) {
        ("Result", "Ok") => ("is_ok()", "is_err()"),
        ("Result", "Err") => ("is_err()", "is_ok()"),
        ("Option", "Some") => ("is_some()", "is_none()"),
        ("Option", "None") => ("is_none()", "is_some()"),
        ("Poll", "Ready") => ("is_ready()", "is_pending()"),
        ("Poll", "Pending") => ("is_pending()", "is_ready()"),
        ("IpAddr", "V4") => ("is_ipv4()", "is_ipv6()"),
        ("IpAddr", "V6") => ("is_ipv6()", "is_ipv4()"),
        _ => return None,
    })
}

/// `true` or `false` as a pattern.
fn bool_pattern(cx: &Cx, tree: &Tree, p: Pid) -> Option<bool> {
    let (a, n) = tree.pat_spans[p as usize];
    match syntax::snippet(cx.low.c.r.s, a, n) {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn if_let(cx: &mut Cx, tree: &Tree, k: Id, pattern: Pid, value: Id) {
    let (a, n) = tree.pat_spans[pattern as usize];
    if cx.from_macro(a) || !expr::written(cx, tree, value) {
        return;
    }
    let keyword = {
        let (ea, node) = expr::at(tree, k);
        match cx.ast(ea).nodes[node as usize].kind {
            K::While => "while",
            K::LetCond => "",
            _ => "if",
        }
    };
    if let Some(value_is) = bool_pattern(cx, tree, pattern) {
        let not = if value_is { "" } else { "!" };
        let help = format!("help: consider using the condition directly: `{not}{}`", expr::snippet(cx, tree, value));
        cx.emit(&REDUNDANT, (a, n), "using `if let` to pattern match a bool", vec![(NOWHERE, help)]);
        return;
    }
    let Some((method, _)) = variant(cx, tree, pattern) else { return };
    // `while let Some(_) = iter.next()` is for another lint.
    if let E::Call(f, ref args) = tree.exprs[value as usize].e
        && args.len() == 1
        && cx.called(tree, f).is_some_and(|d| cx.name(d) == "next" && matches!(cx.method_of(d), Some(MethodOf::Trait("Iterator", "core"))))
        && keyword == "while"
    {
        return;
    }
    let help = format!("help: consider using `{method}`: `{}.{method}`", expr::snippet(cx, tree, value));
    cx.emit(&REDUNDANT, (a, n), "redundant pattern matching", vec![(NOWHERE, help)]);
}

/// `true` or `false`, maybe in a block of its own.
fn literal(cx: &Cx, tree: &Tree, x: Id) -> Option<bool> {
    let mut x = x;
    while let E::Block(ref stmts, Some(end)) = tree.exprs[x as usize].e {
        if !stmts.is_empty() {
            return None;
        }
        x = end;
    }
    let (a, n) = expr::at(tree, x);
    match syntax::snippet(cx.low.c.r.s, a, n) {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn two_arms(cx: &mut Cx, tree: &Tree, k: Id, arms: &[(Pid, Option<Id>, Id)]) {
    let &[(first, guard, first_body), (second, None, second_body)] = arms else { return };
    let (Some(one), Some(two)) = (literal(cx, tree, first_body), literal(cx, tree, second_body)) else { return };
    if one == two {
        return;
    }
    let Some((method, opposite)) = variant(cx, tree, first) else { return };
    let rest = matches!(tree.pats[second as usize].p, P::Wild) || variant(cx, tree, second).is_some_and(|v| v.0 == opposite);
    // With a guard, only the one way round says `is_x() && guard`.
    if !rest || guard.is_some() && !one {
        return;
    }
    // A `let` in the guard cannot follow a method.
    if guard.is_some_and(|g| expr::subtree(cx, tree, g).into_iter().any(|x| matches!(tree.exprs[x as usize].e, E::Let(..)))) {
        return;
    }
    let method = if one { method } else { opposite };
    let help = format!("help: consider using `{method}`");
    cx.emit(&REDUNDANT, expr::at(tree, k), "redundant pattern matching", vec![(NOWHERE, help)]);
}

/// `matches!(x, Some(_))`
fn matches_macro(cx: &mut Cx, tree: &Tree, k: Id) {
    let E::Match(_, ref arms) = tree.exprs[k as usize].e else { return };
    let Some(&(first, guard, _)) = arms.first() else { return };
    let (a, _) = expr::at(tree, k);
    let Some(&(ca, call)) = cx.low.c.r.s.outside.get(&a) else { return };
    if cx.from_macro(ca) || !syntax::snippet(cx.low.c.r.s, ca, call).starts_with("matches") {
        return;
    }
    if bool_pattern(cx, tree, first).is_some() && guard.is_none() {
        cx.emit(&REDUNDANT, (ca, call), "using `matches!` to pattern match a bool", vec![]);
    } else if let Some((method, _)) = variant(cx, tree, first) {
        let help = format!("help: consider using `{method}`");
        cx.emit(&REDUNDANT, (ca, call), "redundant pattern matching", vec![(NOWHERE, help)]);
    }
}
