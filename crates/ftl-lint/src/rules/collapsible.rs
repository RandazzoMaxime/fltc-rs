//! `collapsible_if` and `collapsible_else_if`.

use ftl_syntax::ast::Id;
use ftl_syntax::{Ast, Kind as K};

use crate::{Cx, Group, Lint, Pass, Rule, lint, syntax};

static COLLAPSIBLE_IF: Lint = lint("clippy::collapsible_if", Group::Style);
static COLLAPSIBLE_ELSE_IF: Lint = lint("clippy::collapsible_else_if", Group::Pedantic);

pub static RULES: &[Rule] = &[Rule { lints: &[&COLLAPSIBLE_IF, &COLLAPSIBLE_ELSE_IF], pass: Pass::Item(ifs) }];

/// `{condition, block, else}`.
fn parts(ast: &Ast, x: Id) -> (Id, Id, Id) {
    let l = ast.list(ast.nodes[x as usize].a);
    (l[0], l[1], l[2])
}

/// The `if` that is all a block has.
fn only_if(ast: &Ast, block: Id) -> Option<Id> {
    let n = ast.nodes[block as usize];
    if n.kind != K::Block || ast.tokens.kind[n.tok as usize] != b'{' {
        return None;
    }
    let &[mut s] = ast.list(n.a) else { return None };
    if ast.nodes[s as usize].kind == K::Semi {
        s = ast.nodes[s as usize].a;
    }
    (ast.nodes[s as usize].kind == K::If).then_some(s)
}

/// Whether there is only space between a `{` and what follows it: comments and attributes count.
fn nothing_before(cx: &Cx, a: u32, open: u32, x: Id) -> bool {
    let t = &cx.ast(a).tokens;
    let tok = cx.ast(a).nodes[x as usize].tok;
    let s = cx.low.c.r.s;
    tok == open + 1 && s.text.get(t.start[open as usize] as usize + 1..t.start[tok as usize] as usize).is_some_and(|b| b.trim().is_empty())
}

fn condition_has_let(ast: &Ast, c: Id) -> bool {
    let mut found = false;
    syntax::walk(ast, c, &mut |x| {
        found |= ast.nodes[x as usize].kind == K::LetCond;
        !found && !matches!(ast.nodes[x as usize].kind, K::Block)
    });
    found
}

fn ifs(cx: &mut Cx) {
    let a = cx.def(cx.d).ast;
    let nodes = super::statements::written(cx);
    let ast = cx.ast(a);
    let t = &ast.tokens;
    let chains = cx.low.c.r.s.crates[cx.krate() as usize].unit.edition >= 2024 && cx.msrv_is(1, 88);
    for &x in &nodes {
        let n = ast.nodes[x as usize];
        if n.kind != K::If || t.from(n.tok) != 0 {
            continue;
        }
        let (cond, then, other) = parts(ast, x);
        if other != 0 {
            let single = |b: Id| only_if(ast, b).is_some_and(|i| parts(ast, i).2 != 0);
            if ast.nodes[other as usize].kind == K::Block
                && let Some(inner) = only_if(ast, other)
                && !(single(then) && single(other))
                && nothing_before(cx, a, ast.nodes[other as usize].tok, inner)
                && t.from(ast.nodes[inner as usize].tok) == 0
            {
                cx.emit_at(&COLLAPSIBLE_ELSE_IF, (a, inner), ast.nodes[other as usize].tok, "this `else { if .. }` block can be collapsed", vec![]);
            }
        } else if (chains || !condition_has_let(ast, cond))
            && let Some(inner) = only_if(ast, then)
            && parts(ast, inner).2 == 0
            && (chains || !condition_has_let(ast, parts(ast, inner).0))
            && nothing_before(cx, a, ast.nodes[then as usize].tok, inner)
            && t.from(ast.nodes[inner as usize].tok) == 0
        {
            // The attributes around the inner one count.
            cx.emit_at(&COLLAPSIBLE_IF, (a, inner), n.tok, "this `if` statement can be collapsed", vec![]);
        }
    }
}
