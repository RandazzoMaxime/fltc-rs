//! Sums and divisions that the library has a method for.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::Kind;

use crate::{Cx, Group, Lint, Pass, Rule, lint, syntax};

static DIV_CEIL: Lint = lint("clippy::manual_div_ceil", Group::Complexity);

pub static RULES: &[Rule] = &[Rule { lints: &[&DIV_CEIL], pass: Pass::Body(div_ceil) }];

fn number(tree: &Tree, x: Id) -> Option<u128> {
    match tree.exprs[x as usize].e {
        E::Int(n) => Some(n.get()),
        _ => None,
    }
}

/// `(x + y - 1) / y`
fn div_ceil(cx: &mut Cx, tree: &Tree) {
    if !cx.msrv_is(1, 73) {
        return;
    }
    for (k, x) in tree.exprs.iter().enumerate() {
        let E::Bin(K::Div, left, by) = x.e else { continue };
        // Only without sign.
        if !matches!(cx.kind(x.ty), Kind::Prim(p) if ftl_resolve::PRIMITIVES[p as usize].starts_with('u')) {
            continue;
        }
        let E::Bin(op, a, b) = tree.exprs[left as usize].e else { continue };
        let at = tree.spans[k];
        if cx.from_macro(at.0) {
            continue;
        }
        let same = |cx: &Cx, x: Id, y: Id| {
            let ((a, m), (b, n)) = (tree.spans[x as usize], tree.spans[y as usize]);
            let s = cx.low.c.r.s;
            number(tree, x).is_some_and(|v| number(tree, y) == Some(v)) || syntax::snippet(s, a, m) == syntax::snippet(s, b, n)
        };
        // Whether `x` is `y - 1`.
        let one_less = |cx: &Cx, x: Id, y: Id| match tree.exprs[x as usize].e {
            E::Bin(K::Sub, l, one) => number(tree, one) == Some(1) && same(cx, l, y),
            _ => number(tree, x).is_some_and(|v| number(tree, y) == Some(v + 1)),
        };
        let found = match op {
            K::Add => one_less(cx, b, by) || one_less(cx, a, by),
            K::Sub => number(tree, b) == Some(1) && matches!(tree.exprs[a as usize].e, E::Bin(K::Add, _, r) if same(cx, r, by)),
            _ => false,
        };
        if found {
            // For rustc, parentheses around it are part of the expression.
            let ast = cx.ast(at.0);
            let around = (at.1 as usize + 1..ast.nodes.len()).take(8).find(|&p| ast.nodes[p].kind == K::Paren && ast.nodes[p].a == at.1);
            let at = (at.0, around.map_or(at.1, |p| p as u32));
            cx.emit(&DIV_CEIL, at, "manually reimplementing `div_ceil`", vec![]);
        }
    }
}
