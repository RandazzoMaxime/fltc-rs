//! `needless_return` and `let_unit_value`.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, P, Stmt, Tree};
use ftl_types::ty::Kind;

use super::bcommon::{between, body_nodes, let_at, node, span};
use crate::{Cx, Group, Lint, Pass, Rule, lint, parents, syntax};

static NEEDLESS_RETURN: Lint = lint("clippy::needless_return", Group::Style);
static LET_UNIT: Lint = lint("clippy::let_unit_value", Group::Style);

pub static RULES: &[Rule] = &[
    Rule { lints: &[&NEEDLESS_RETURN], pass: Pass::Body(needless_return) },
    Rule { lints: &[&LET_UNIT], pass: Pass::Body(let_unit) },
];

/// Whether a temporary of the value could live longer without the `return`, and matter.
fn leaks(cx: &Cx, tree: &Tree, up: &[Id], value: Id) -> bool {
    (0..tree.exprs.len() as Id).any(|k| {
        let (E::Ref(_, y) | E::OverDeref(y)) = tree.exprs[k as usize].e else { return false };
        let temporary = matches!(tree.exprs[y as usize].e, E::Call(..) | E::CallTrait(..));
        let ty = tree.exprs[y as usize].ty;
        temporary && !matches!(cx.kind(ty), Kind::Prim(_) | Kind::Ref(..) | Kind::Ptr(..)) && super::bcommon::within(up, k, value)
    })
}

/// The `return`s in the places that give the value of a function or closure.
fn last(cx: &Cx, a: u32, x: u32, out: &mut Vec<u32>) {
    let ast = cx.ast(a);
    let n = ast.nodes[x as usize];
    match n.kind {
        K::Return => out.push(x),
        K::Semi => last(cx, a, n.a, out),
        K::Block => {
            // Only plain blocks, or `unsafe` ones.
            if n.b != 0 && cx.text_or(a, n.b) != "unsafe" {
                return;
            }
            let Some(&end) = ast.list(n.a).last() else { return };
            let (first, close) = (span(cx, a, end).0, span(cx, a, x).1);
            if first < close && !between(cx, a, first, close).contains("cfg") && !matches!(ast.nodes[end as usize].kind, K::Let | K::With) {
                last(cx, a, end, out);
            }
        }
        K::If => {
            let parts = ast.list(n.a);
            for &p in &parts[1..] {
                if p != 0 {
                    last(cx, a, p, out);
                }
            }
        }
        K::Match => {
            for &arm in ast.list(n.b) {
                let arm = ast.nodes[arm as usize];
                if arm.kind == K::Arm
                    && let &[.., body] = ast.list(arm.a)
                {
                    last(cx, a, body, out);
                }
            }
        }
        _ => {}
    }
}

/// A bare `return` among arms that give values cannot just go.
fn arm_of_value(cx: &Cx, tree: &Tree, up: &[Id], a: u32, x: u32) -> bool {
    let Some(mut k) = (0..tree.exprs.len()).find(|&k| tree.spans[k] == (a, x) && matches!(tree.exprs[k].e, E::Return(_))).map(|k| k as Id) else { return false };
    while up[k as usize] != Id::MAX {
        k = up[k as usize];
        if matches!(tree.exprs[k as usize].e, E::Match(..)) {
            return !matches!(cx.kind(tree.exprs[k as usize].ty), Kind::Tuple(l) if cx.low.c.t.get(l).is_empty());
        }
    }
    false
}

fn needless_return(cx: &mut Cx, tree: &Tree) {
    if cx.def(cx.d).kind != K::Fn {
        return;
    }
    let Some((a, nodes)) = body_nodes(cx) else { return };
    let ast = cx.ast(a);
    let body = cx.parts(cx.d)[4];
    let mut found = vec![];
    last(cx, a, body, &mut found);
    for x in nodes {
        let n = ast.nodes[x as usize];
        if n.kind == K::Closure
            && let &[_, _, b] = ast.list(n.a)
        {
            last(cx, a, b, &mut found);
        }
    }
    if found.is_empty() {
        return;
    }
    let up = parents(tree);
    for x in found {
        if ast.tokens.from(ast.nodes[x as usize].tok) != 0 {
            continue;
        }
        let value = tree.exprs.iter().enumerate().find_map(|(k, e)| match e.e {
            E::Return(v) if tree.spans[k] == (a, x) => Some(v),
            _ => None,
        });
        match value {
            Some(Some(v)) if leaks(cx, tree, &up, v) => {}
            Some(None) if arm_of_value(cx, tree, &up, a, x) => {}
            Some(_) => cx.emit(&NEEDLESS_RETURN, (a, x), "unneeded `return` statement", vec![]),
            None => {}
        }
    }
}

fn let_unit(cx: &mut Cx, tree: &Tree) {
    for x in &tree.exprs {
        let E::Block(ref stmts, _) = x.e else { continue };
        for s in stmts.iter() {
            let &Stmt::Let(pat, Some(init), None) = s else { continue };
            if !matches!(cx.kind(tree.pats[pat as usize].ty), Kind::Tuple(l) if cx.low.c.t.get(l).is_empty()) {
                continue;
            }
            // `let () = ..;` and `let x = ();` say what they mean.
            if matches!(tree.pats[pat as usize].p, P::Tuple(ref l) if l.is_empty()) || matches!(tree.exprs[init as usize].e, E::Tuple(ref l) if l.is_empty()) {
                continue;
            }
            let (a, p) = tree.pat_spans[pat as usize];
            let (b, v) = node(cx, tree, init);
            if a != b || cx.from_macro(a) || v.kind == K::Await {
                continue;
            }
            // `let` and, before the `=`, no type: with one, what is made may depend on it.
            let mut tok = span(cx, a, p).0;
            let end = span(cx, a, p).1;
            while tok > 0 && cx.text_or(a, tok as u32) != "let" {
                tok -= 1;
            }
            let t = &cx.ast(a).tokens;
            // An attribute in front may be a `cfg`.
            if t.from(tok as u32) != 0 || t.kind.get(end + 1) != Some(&b'=') || tok > 0 && t.kind[tok - 1] == b']' {
                continue;
            }
            let whole = syntax::snippet(cx.low.c.r.s, b, tree.spans[init as usize].1);
            if whole.contains("cfg") {
                continue;
            }
            let at = let_at(cx, a, tok as u32);
            cx.emit(&LET_UNIT, at, "this let-binding has unit value", vec![]);
        }
    }
}
