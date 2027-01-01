//! A `match` or `if let` that only says whether a pattern matches.

use ftl_syntax::Kind as K;
use ftl_syntax::ast::Id as Node;
use ftl_types::tree::{E, Id, Tree};

use crate::expr::{self, ty, written};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint, syntax};

static MATCH_LIKE: Lint = lint("clippy::match_like_matches_macro", Group::Style);

pub static RULES: &[Rule] = &[Rule { lints: &[&MATCH_LIKE], pass: Pass::Body(like) }];

fn like(cx: &mut Cx, tree: &Tree) {
    if !cx.msrv_is(1, 42) {
        return;
    }
    for k in expr::walk(cx, tree).order {
        if written(cx, tree, k) && matches!(cx.kind(ty(tree, k)), ftl_types::ty::Kind::Prim(_)) {
            match_expression(cx, tree, k);
            if_let(cx, tree, k);
        }
    }
}

/// `true`, `false`, or a block of one of them.
fn literal(cx: &Cx, a: u32, x: Node) -> Option<bool> {
    let ast = cx.ast(a);
    let n = ast.nodes[x as usize];
    if n.kind == K::Block {
        return match if n.a == 0 { &[][..] } else { ast.list(n.a) } {
            &[one] if ast.nodes[one as usize].kind != K::Semi => literal(cx, a, one),
            _ => None,
        };
    }
    match syntax::snippet(cx.low.c.r.s, a, x) {
        "true" if n.kind == K::Literal => Some(true),
        "false" if n.kind == K::Literal => Some(false),
        _ => None,
    }
}

fn has_comment(cx: &Cx, a: u32, x: Node) -> bool {
    let text = syntax::snippet(cx.low.c.r.s, a, x);
    text.contains("//") || text.contains("/*")
}

/// `Some(_)`, for which `is_some` says it better.
fn some_wild(cx: &Cx, a: u32, pattern: Node) -> bool {
    let text: String = syntax::snippet(cx.low.c.r.s, a, pattern).chars().filter(|c| !c.is_whitespace()).collect();
    text == "Some(_)"
}

fn match_expression(cx: &mut Cx, tree: &Tree, k: Id) {
    let Some(m) = expr::written_match(cx, tree, k) else { return };
    let (a, node) = m.at;
    let Some((&(last, last_guard, last_body), rest)) = m.arms.split_last() else { return };
    let Some(&(_, first_guard, first_body)) = rest.first() else { return };
    let (Some(first), Some(other)) = (literal(cx, a, first_body), literal(cx, a, last_body)) else { return };
    if first == other || last_guard != 0 || cx.ast(a).nodes[last as usize].kind != K::Wild || has_comment(cx, a, node) {
        return;
    }
    let two = rest.len() == 1 && (first_guard == 0 || !syntax::snippet(cx.low.c.r.s, a, first_guard).starts_with("let "));
    let all = rest.iter().all(|&(_, guard, body)| guard == 0 && literal(cx, a, body) == Some(first));
    if !two && !all || rest.iter().any(|&(p, _, _)| p == 0 || some_wild(cx, a, p)) {
        return;
    }
    let text = |x: Node| syntax::snippet(cx.low.c.r.s, a, x).to_string();
    let mut pattern = rest.iter().map(|&(p, _, _)| text(p)).collect::<Vec<_>>().join(" | ");
    if first_guard != 0 {
        pattern = format!("{pattern} if {}", text(first_guard));
    }
    let not = if first { "" } else { "!" };
    let help = format!("help: use `matches!` directly: `{not}matches!({}, {pattern})`", text(m.scrutinee));
    cx.emit(&MATCH_LIKE, (a, node), "match expression looks like `matches!` macro", vec![(NOWHERE, help)]);
}

fn if_let(cx: &mut Cx, tree: &Tree, k: Id) {
    let (a, node) = expr::at(tree, k);
    let ast = cx.ast(a);
    let n = ast.nodes[node as usize];
    if n.kind != K::If || !matches!(tree.exprs[k as usize].e, E::If(..) | E::Match(..)) {
        return;
    }
    let parts = ast.list(n.a);
    let condition = ast.nodes[parts[0] as usize];
    if condition.kind != K::LetCond || parts[2] == 0 || has_comment(cx, a, node) {
        return;
    }
    let (Some(then), Some(other)) = (literal(cx, a, parts[1]), literal(cx, a, parts[2])) else { return };
    if then == other || some_wild(cx, a, condition.a) {
        return;
    }
    let (pattern, value) = (syntax::snippet(cx.low.c.r.s, a, condition.a), syntax::snippet(cx.low.c.r.s, a, condition.b));
    let not = if then { "" } else { "!" };
    let help = format!("help: use `matches!` directly: `{not}matches!({value}, {pattern})`");
    cx.emit(&MATCH_LIKE, (a, node), "`if let .. else` expression looks like `matches!` macro", vec![(NOWHERE, help)]);
}
