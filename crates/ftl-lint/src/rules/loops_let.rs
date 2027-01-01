//! Loops that are a `while let` or a `for`.

use ftl_syntax::Kind as K;
use ftl_syntax::ast::Id as Node;
use ftl_types::tree::{E, Id, P, Tree};
use ftl_types::ty::Kind;

use crate::expr::{self, written};
use crate::{Cx, Group, Lint, MethodOf, Pass, Rule, lint};

static WHILE_LET_LOOP: Lint = lint("clippy::while_let_loop", Group::Complexity);
static ON_ITERATOR: Lint = lint("clippy::while_let_on_iterator", Group::Style);

pub static RULES: &[Rule] = &[Rule { lints: &[&WHILE_LET_LOOP, &ON_ITERATOR], pass: Pass::Body(loops) }];

fn loops(cx: &mut Cx, tree: &Tree) {
    for k in expr::walk(cx, tree).order {
        match tree.exprs[k as usize].e {
            E::Loop(..) => while_let_loop(cx, tree, k),
            E::While(_, condition, body) => on_iterator(cx, tree, k, condition, body),
            _ => {}
        }
    }
}

/// Whether the node is `break` of this loop and nothing else, also in blocks.
fn only_break(cx: &Cx, a: u32, x: Node, label: u32) -> bool {
    let ast = cx.ast(a);
    let n = ast.nodes[x as usize];
    match n.kind {
        // A block with a label of its own is left by the `break` in it.
        K::Block if n.b != 0 && ast.tokens.kind[n.b as usize] == ftl_syntax::lex::LIFETIME => false,
        K::Block => match ast.list(n.a) {
            &[one] => only_break(cx, a, one, label),
            _ => false,
        },
        K::Semi => only_break(cx, a, n.a, label),
        K::Break => n.a == 0 && (n.b == 0 || label != 0 && cx.text(a, n.b - 1) == cx.text(a, label - 1)),
        _ => false,
    }
}

/// The pattern in a node, and whether it matches all, which only names and `_` are sure to.
fn catches_all(cx: &Cx, a: u32, x: Node) -> bool {
    let n = cx.ast(a).nodes[x as usize];
    n.kind == K::Wild || n.kind == K::Bind && n.a == 0
}

/// `Some(x)` or `None` with names in it, which makes a `while let` take the same values.
fn simple_variant(cx: &Cx, a: u32, x: Node) -> bool {
    let ast = cx.ast(a);
    let n = ast.nodes[x as usize];
    let of_option = |path: Node| {
        let n = ast.nodes[path as usize];
        n.kind == K::Path && ast.list(n.a).last().is_some_and(|&s| matches!(cx.text(a, ast.nodes[s as usize].tok), "None" | "Pending"))
    };
    match n.kind {
        K::Path => of_option(x),
        K::CallPat => {
            let path = ast.nodes[n.a as usize];
            let ok = path.kind == K::Path && ast.list(path.a).last().is_some_and(|&s| matches!(cx.text(a, ast.nodes[s as usize].tok), "Some" | "Ready"));
            ok && ast.list(n.b).iter().all(|&p| catches_all(cx, a, p))
        }
        _ => false,
    }
}

fn while_let_loop(cx: &mut Cx, tree: &Tree, k: Id) {
    let (a, node) = expr::at(tree, k);
    let ast = cx.ast(a);
    let n = ast.nodes[node as usize];
    if n.kind != K::Loop || !written(cx, tree, k) {
        return;
    }
    let mut block = n.a;
    while ast.nodes[block as usize].kind == K::With {
        block = ast.nodes[block as usize].b;
    }
    let statements = ast.list(ast.nodes[block as usize].a);
    let Some(&first) = statements.first() else { return };
    let mut x = first;
    if ast.nodes[x as usize].kind == K::Semi {
        x = ast.nodes[x as usize].a;
    }
    let f = ast.nodes[x as usize];
    let (first_value, other) = if f.kind == K::Let {
        let l = ast.list(f.a);
        (l[2], l[3])
    } else {
        (x, 0)
    };
    if first_value == 0 {
        return;
    }
    let v = ast.nodes[first_value as usize];
    let label = n.b;
    let matched = match v.kind {
        K::If => {
            let parts = ast.list(v.a);
            let condition = ast.nodes[parts[0] as usize];
            (condition.kind == K::LetCond && parts[2] != 0 && only_break(cx, a, parts[2], label)).then_some(condition.b)
        }
        K::Match if ast.list(v.b).len() == 2 => {
            let arms = ast.list(v.b);
            let arm = |k: usize| ast.nodes[arms[k] as usize];
            if arm(0).kind != K::Arm || arm(1).kind != K::Arm {
                return;
            }
            let (one, two) = (ast.list(arm(0).a), ast.list(arm(1).a));
            (one[1] == 0 && two[1] == 0 && only_break(cx, a, two[2], label) && (catches_all(cx, a, two[0]) || simple_variant(cx, a, two[0]))).then_some(v.a)
        }
        _ => None,
    };
    let matched = match matched {
        Some(m) => Some(m),
        None => (other != 0 && only_break(cx, a, other, label)).then_some(first_value),
    };
    let Some(matched) = matched else { return };
    // What is left of the body would keep the value alive longer.
    if statements.len() > 1 {
        let found = (0..tree.exprs.len() as Id).rev().find(|&e| tree.spans[e as usize] == (a, matched));
        let Some(e) = found else { return };
        // Also what is made on the way, such as a guard of a lock.
        for x in expr::subtree(cx, tree, e) {
            // A place is not made here.
            if matches!(tree.exprs[x as usize].e, E::Local(_) | E::Field(..) | E::Deref(_) | E::Static(_) | E::Index(..)) {
                continue;
            }
            let t = expr::ty(tree, x);
            if expr::has_drop(cx, t, 0) {
                return;
            }
        }
    }
    cx.emit(&WHILE_LET_LOOP, (a, node), "this loop could be written as a `while let` loop", vec![]);
}

/// The local and fields that a place is made of, if nothing else happens in it.
fn place(tree: &Tree, mut x: Id) -> Option<(u32, Vec<u32>)> {
    let mut fields = vec![];
    loop {
        match tree.exprs[x as usize].e {
            E::Local(l) => {
                fields.reverse();
                return Some((l, fields));
            }
            E::Field(y, f) => {
                fields.push(f);
                x = y;
            }
            E::Deref(y) | E::Ref(_, y) | E::OverDeref(y) | E::Coerce(y) => x = y,
            E::Index(y, _) | E::OverIndex(y, _) => {
                fields.clear();
                x = y;
            }
            _ => return None,
        }
    }
}

fn on_iterator(cx: &mut Cx, tree: &Tree, k: Id, condition: Id, body: Id) {
    let E::Let(pattern, value) = tree.exprs[condition as usize].e else { return };
    let (a, node) = expr::at(tree, k);
    if !written(cx, tree, k) || cx.ast(a).nodes[node as usize].kind != K::While {
        return;
    }
    let P::Adt(variant, ref fields) = tree.pats[pattern as usize].p else { return };
    if cx.name(variant) != "Some" || cx.crate_of(variant) != "core" || !fields.iter().all(|f| expr::irrefutable(cx, tree, f.1)) {
        return;
    }
    let E::Call(f, ref args) = tree.exprs[value as usize].e else { return };
    if args.len() != 1 || expr::node(cx, tree, value) != K::Method {
        return;
    }
    let Some(d) = cx.called(tree, f) else { return };
    if cx.name(d) != "next" || !matches!(cx.method_of(d), Some(MethodOf::Trait("Iterator", "core"))) {
        return;
    }
    let Some((local, fields)) = place(tree, args[0]) else { return };
    // The body may not use what is iterated, or what it is in.
    for x in expr::subtree(cx, tree, body) {
        let conflicts = match tree.exprs[x as usize].e {
            E::Local(l) if l == local => true,
            E::Closure(n) => {
                let inner = cx.low.c.closures[n as usize].body;
                expr::uses(cx, tree, inner, local)
            }
            _ => false,
        };
        if conflicts && (fields.is_empty() || !other_field(cx, tree, body, local, &fields)) {
            return;
        }
    }
    // `while let Some(x) = iter.next()` through a reference to an iterator.
    if let Kind::Dyn(..) = cx.kind(cx.peel(expr::ty(tree, args[0]))) {
        return;
    }
    cx.emit(&ON_ITERATOR, (a, node), "this loop could be written as a `for` loop", vec![]);
}

/// Whether every use of the local in the body is of a field that the iterator is not in.
fn other_field(cx: &mut Cx, tree: &Tree, body: Id, local: u32, fields: &[u32]) -> bool {
    let all = expr::subtree(cx, tree, body);
    let apart = |x: Id| place(tree, x).is_some_and(|(l, f)| l == local && !f.is_empty() && !f.starts_with(fields) && !fields.starts_with(&f));
    let uses = all.iter().filter(|&&x| matches!(tree.exprs[x as usize].e, E::Local(l) if l == local)).count();
    let covered = all.iter().filter(|&&x| matches!(tree.exprs[x as usize].e, E::Field(y, _) if matches!(tree.exprs[y as usize].e, E::Local(l) if l == local) && apart(x))).count();
    uses == covered
}
