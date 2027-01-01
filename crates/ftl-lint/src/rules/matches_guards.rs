//! A guard that the pattern of the arm could say.

use ftl_syntax::Kind as K;
use ftl_syntax::ast::Id as Node;
use ftl_types::tree::{E, Id, P, Pid, Tree};

use crate::expr::{self, Written, ty};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint, syntax};

static GUARDS: Lint = lint("clippy::redundant_guards", Group::Complexity);

pub static RULES: &[Rule] = &[Rule { lints: &[&GUARDS], pass: Pass::Body(guards) }];

fn guards(cx: &mut Cx, tree: &Tree) {
    for k in expr::walk(cx, tree).order {
        let E::Match(_, ref arms) = tree.exprs[k as usize].e else { continue };
        let Some(m) = expr::written_match(cx, tree, k) else { continue };
        for (i, &(pattern, guard, body)) in arms.iter().enumerate() {
            if let Some(guard) = guard {
                check(cx, tree, &m, i, pattern, guard, body);
            }
        }
    }
}

/// The local, if the pattern binds it once, by value, and the body does not use it.
fn bound_once(cx: &mut Cx, tree: &Tree, x: Id, pattern: Pid, body: Id) -> Option<u32> {
    let E::Local(local) = tree.exprs[expr::unadjusted(tree, x) as usize].e else { return None };
    let mut count = 0;
    let mut left = vec![pattern];
    let mut by_value = false;
    while let Some(p) = left.pop() {
        match tree.pats[p as usize].p {
            P::Bind(l, by, sub) => {
                if l == local {
                    count += 1;
                    by_value = by == ftl_types::tree::By::Value && sub.is_none();
                }
                left.extend(sub);
            }
            P::Adt(_, ref l) | P::Tuple(ref l) => left.extend(l.iter().map(|x| x.1)),
            P::Slice(ref a, b, ref c) => left.extend(a.iter().chain(&b).chain(c)),
            P::Or(ref l) => left.extend(l),
            P::Deref(q) => left.push(q),
            _ => {}
        }
    }
    (count == 1 && by_value && !expr::uses(cx, tree, body, local)).then_some(local)
}

/// Whether the written expression can be written as a pattern.
fn can_be_pattern(cx: &Cx, a: u32, x: Node) -> bool {
    let ast = cx.ast(a);
    let n = ast.nodes[x as usize];
    let text = syntax::snippet(cx.low.c.r.s, a, x);
    match n.kind {
        K::Literal => !text.starts_with('c'),
        K::Ref => can_be_pattern(cx, a, n.a),
        K::Neg => true,
        // A variant or a structure, not a constant or a local.
        K::Path => text.rsplit("::").next().is_some_and(|s| s.starts_with(char::is_uppercase) && s.chars().any(char::is_lowercase)),
        K::Call => {
            let head = text.split('(').next().unwrap_or("");
            head.rsplit("::").next().is_some_and(|s| s.starts_with(char::is_uppercase))
                && if n.b == 0 { true } else { ast.list(n.b).iter().all(|&y| can_be_pattern(cx, a, y)) }
        }
        K::Tuple | K::ArrayExpr => n.a == 0 || ast.list(n.a).iter().all(|&y| can_be_pattern(cx, a, y)),
        _ => false,
    }
}

fn check(cx: &mut Cx, tree: &Tree, m: &Written, i: usize, pattern: Pid, guard: Id, body: Id) {
    let (a, _) = m.at;
    let written_guard = m.arms[i].1;
    if written_guard == 0 {
        return;
    }
    let ast = cx.ast(a);
    let g = ast.nodes[written_guard as usize];
    let found = if g.kind == K::MacroCall && syntax::snippet(cx.low.c.r.s, a, written_guard).starts_with("matches!") {
        let E::Match(scrutinee, _) = tree.exprs[expr::unadjusted(tree, guard) as usize].e else { return };
        bound_once(cx, tree, scrutinee, pattern, body).is_some()
    } else if let E::Let(_, value) = tree.exprs[guard as usize].e {
        bound_once(cx, tree, value, pattern, body).is_some()
    } else if let Some((K::Eq, l, r)) = expr::binary(cx, tree, guard) {
        if g.kind != K::Eq || ty(tree, l) != ty(tree, r) {
            return;
        }
        let other = if bound_once(cx, tree, l, pattern, body).is_some() {
            g.b
        } else if bound_once(cx, tree, r, pattern, body).is_some() {
            g.a
        } else {
            return;
        };
        can_be_pattern(cx, a, other)
    } else if let E::Call(f, ref args) = tree.exprs[guard as usize].e {
        if g.kind != K::Method {
            return;
        }
        let args = args.to_vec();
        let Some(d) = cx.called(tree, f) else { return };
        let Some(&receiver) = args.first() else { return };
        if bound_once(cx, tree, receiver, pattern, body).is_none() || !matches!(cx.crate_of(d), "core" | "alloc") {
            return;
        }
        let t = cx.peel(ty(tree, expr::unadjusted(tree, receiver)));
        let slice = matches!(cx.kind(t), ftl_types::ty::Kind::Slice(_) | ftl_types::ty::Kind::Array(..));
        match cx.name(d) {
            "is_empty" => slice || cx.low.c.show(t) == "str" && !expr::in_const(cx),
            "starts_with" | "ends_with" if slice && args.len() == 2 => {
                let call = syntax::snippet(cx.low.c.r.s, a, written_guard);
                call.contains("(&[")
            }
            _ => false,
        }
    } else {
        false
    };
    if found {
        let help = "help: try: put it in the pattern".to_string();
        cx.emit(&GUARDS, (a, written_guard), "redundant guard", vec![(NOWHERE, help)]);
    }
}
