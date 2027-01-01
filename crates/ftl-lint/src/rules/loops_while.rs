//! Loops whose end does not depend on what they do, or that a counter or a `pop` says better.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Stmt, Tree};
use ftl_types::ty::Kind;

use crate::expr::{self, ty, written};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static EMPTY: Lint = lint("clippy::empty_loop", Group::Suspicious);
static IMMUTABLE: Lint = lint("clippy::while_immutable_condition", Group::Correctness);
static POP: Lint = lint("clippy::manual_while_let_some", Group::Style);

pub static RULES: &[Rule] = &[Rule { lints: &[&EMPTY, &IMMUTABLE, &POP], pass: Pass::Body(loops) }];

fn loops(cx: &mut Cx, tree: &Tree) {
    for k in expr::walk(cx, tree).order {
        match tree.exprs[k as usize].e {
            E::Loop(_, body) => empty(cx, tree, k, body),
            E::While(_, condition, body) => {
                immutable(cx, tree, condition, body);
                pop(cx, tree, k, condition, body);
            }
            _ => {}
        }
    }
}

fn empty(cx: &mut Cx, tree: &Tree, k: Id, body: Id) {
    let (a, node) = expr::at(tree, k);
    let ast = cx.ast(a);
    let n = ast.nodes[node as usize];
    if !written(cx, tree, k) || n.kind != K::Loop {
        return;
    }
    let block = ast.nodes[n.a as usize];
    if block.kind != K::Block || block.a != 0 && !ast.list(block.a).is_empty() {
        return;
    }
    let _ = body;
    if cx.low.attribute(cx.d, "panic_handler").is_some() {
        return;
    }
    let help = "help: you should either use `panic!()` or add `std::thread::sleep(..);` to the loop body";
    cx.emit(&EMPTY, (a, node), "empty `loop {}` wastes CPU cycles", vec![(NOWHERE, help.into())]);
}

fn immutable(cx: &mut Cx, tree: &Tree, condition: Id, body: Id) {
    if !written(cx, tree, condition) || matches!(tree.exprs[condition as usize].e, E::Let(..)) || expr::constant(cx, tree, condition).is_some() {
        return;
    }
    let mut locals = vec![];
    let mut mutable_static = false;
    for x in expr::subtree(cx, tree, condition) {
        match tree.exprs[x as usize].e {
            // Nothing is known about what a call reads.
            E::Call(..) | E::CallTrait(..) | E::OverDeref(_) | E::OverIndex(..) | E::Panic(_) => return,
            E::Local(l) => locals.push(l),
            E::Static(d) => {
                let def = cx.def(d);
                let tok = cx.ast(def.ast).nodes[def.node as usize].tok;
                mutable_static |= cx.text_or(def.ast, tok + 1) == "mut" || cx.text_or(def.ast, tok.saturating_sub(1)) == "mut";
            }
            _ => {}
        }
    }
    if locals.is_empty() {
        return;
    }
    // A `&mut` that is used may be what the condition reads through.
    let through = |x: Id| matches!(tree.exprs[x as usize].e, E::Local(l) if locals.contains(&l)) && matches!(cx.kind(ty(tree, x)), Kind::Ref(true, _));
    if expr::subtree(cx, tree, body).into_iter().any(|x| match tree.exprs[x as usize].e {
        E::Call(_, ref args) => args.iter().any(|&y| through(expr::unadjusted(tree, y)) || through(y)),
        _ => false,
    }) {
        return;
    }
    if mutable_static || locals.iter().any(|&l| expr::changes(cx, tree, body, l) || expr::changes(cx, tree, condition, l)) {
        return;
    }
    let ends = expr::subtree(cx, tree, body).into_iter().any(|x| matches!(tree.exprs[x as usize].e, E::Return(_) | E::Break(..)));
    let mut notes = vec![(NOWHERE, "note: this may lead to an infinite or to a never running loop".to_string())];
    if ends {
        notes.push((NOWHERE, "note: this loop contains `return`s or `break`s".into()));
        notes.push((NOWHERE, "help: rewrite it as `if cond { loop { } }`".into()));
    }
    cx.emit(&IMMUTABLE, expr::at(tree, condition), "variables in the condition are not mutated in the loop body", notes);
}

fn pop(cx: &mut Cx, tree: &Tree, k: Id, condition: Id, body: Id) {
    let E::Not(empty) = tree.exprs[condition as usize].e else { return };
    if !written(cx, tree, k) {
        return;
    }
    let Some(vec) = expr::call_of(cx, tree, empty, "Vec", "is_empty", 0) else { return };
    let E::Block(ref stmts, _) = tree.exprs[body as usize].e else { return };
    let Some(first) = stmts.first().cloned() else { return };
    // `v.pop().unwrap()` or `.expect(..)` of the same vector.
    let popped = |cx: &mut Cx, x: Id| {
        let inner = expr::call_of(cx, tree, x, "Option", "unwrap", 0).or_else(|| expr::call_of(cx, tree, x, "Option", "expect", 1));
        let Some(inner) = inner else { return false };
        match expr::call_of(cx, tree, inner, "Vec", "pop", 0) {
            Some(r) => expr::same(cx, tree, r, vec),
            None => false,
        }
    };
    let at = match first {
        Stmt::Let(p, Some(v), _) if popped(cx, v) => {
            let (a, n) = tree.pat_spans[p as usize];
            let ast = cx.ast(a);
            let found = (0..ast.nodes.len()).find(|&x| ast.nodes[x].kind == K::Let && ast.list(ast.nodes[x].a)[0] == n);
            found.map(|x| (a, x as u32))
        }
        Stmt::Expr(x) => match tree.exprs[x as usize].e {
            E::Call(f, ref args) => {
                let args = args.to_vec();
                let skip = (expr::node(cx, tree, x) == K::Method) as usize;
                let _ = f;
                args.into_iter().skip(skip).find(|&y| popped(cx, y)).map(|y| expr::at(tree, y))
            }
            _ => None,
        },
        _ => None,
    };
    if let Some(at) = at {
        cx.emit(&POP, at, "you seem to be trying to pop elements from a `Vec` in a loop", vec![]);
    }
}
