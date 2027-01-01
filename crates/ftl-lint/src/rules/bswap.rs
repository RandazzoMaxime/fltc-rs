//! Swaps written out, and a few more things that are read from what is written.

use ftl_syntax::Kind as K;

use super::bcommon::{body_nodes, tokens};
use crate::{Cx, Group, Lint, Pass, Rule, lint, syntax};

static MANUAL_SWAP: Lint = lint("clippy::manual_swap", Group::Complexity);
static ALMOST_SWAPPED: Lint = lint("clippy::almost_swapped", Group::Correctness);
static ROUNDING: Lint = lint("clippy::unused_rounding", Group::Nursery);
static REF_OPTION_REF: Lint = lint("clippy::ref_option_ref", Group::Pedantic);
static NE_IMPL: Lint = lint("clippy::partialeq_ne_impl", Group::Complexity);

pub static RULES: &[Rule] = &[
    Rule { lints: &[&MANUAL_SWAP, &ALMOST_SWAPPED], pass: Pass::Item(swaps) },
    Rule { lints: &[&REF_OPTION_REF], pass: Pass::Item(ref_option_ref) },
    Rule { lints: &[&NE_IMPL], pass: Pass::Item(ne_impl) },
    Rule { lints: &[&ROUNDING], pass: Pass::Item(rounding) },
];

/// Whether an expression is a place that reading twice does not change.
fn place(cx: &Cx, a: u32, x: u32) -> bool {
    let n = cx.ast(a).nodes[x as usize];
    match n.kind {
        K::Path | K::Literal => true,
        K::FieldOf | K::Deref => place(cx, a, n.a),
        K::Index => place(cx, a, n.a) && place(cx, a, n.b),
        _ => false,
    }
}

fn swaps(cx: &mut Cx) {
    let Some((a, nodes)) = body_nodes(cx) else { return };
    let ast = cx.ast(a);
    // `to = from;`
    let assigned = |x: u32| {
        let n = ast.nodes[x as usize];
        let n = if n.kind == K::Semi { ast.nodes[n.a as usize] } else { return None };
        (n.kind == K::Assign).then_some((n.a, n.b))
    };
    let same = |cx: &Cx, x: u32, y: u32| place(cx, a, x) && place(cx, a, y) && tokens(cx, a, x) == tokens(cx, a, y);
    for x in nodes {
        let n = ast.nodes[x as usize];
        if n.kind != K::Block || n.a == 0 || ast.tokens.from(n.tok) != 0 {
            continue;
        }
        let stmts = ast.list(n.a);
        for w in stmts.windows(3) {
            let l = ast.nodes[w[0] as usize];
            if l.kind == K::Let
                && let &[pat, _, value, _] = ast.list(l.a)
                && value != 0
                && let (Some((to1, from1)), Some((to2, from2))) = (assigned(w[1]), assigned(w[2]))
                && ast.nodes[pat as usize].kind != K::Or
                && tokens(cx, a, pat).last() == tokens(cx, a, from2).first()
                && tokens(cx, a, from2).len() == 1
                && same(cx, value, to1)
                && same(cx, from1, to2)
            {
                let (p, q) = (ast.nodes[to1 as usize], ast.nodes[to2 as usize]);
                let s = cx.low.c.r.s;
                let text = if p.kind == K::Index && q.kind == K::Index && tokens(cx, a, p.a) == tokens(cx, a, q.a) {
                    format!("this looks like you are swapping elements of `{}` manually", syntax::snippet(s, a, p.a))
                } else {
                    format!("this looks like you are swapping `{}` and `{}` manually", syntax::snippet(s, a, to1), syntax::snippet(s, a, to2))
                };
                cx.emit(&MANUAL_SWAP, (a, w[0]), text, vec![]);
            }
        }
        for w in stmts.windows(2) {
            if let (Some((to1, from1)), Some((to2, from2))) = (assigned(w[0]), assigned(w[1]))
                && same(cx, to1, from2)
                && same(cx, to2, from1)
                && !same(cx, to2, from2)
            {
                let s = cx.low.c.r.s;
                let text = format!("this looks like you are trying to swap `{}` and `{}`", syntax::snippet(s, a, to1), syntax::snippet(s, a, to2));
                cx.emit(&ALMOST_SWAPPED, (a, to1), text, vec![]);
            }
        }
    }
}

/// `&Option<&T>`, wherever a type is written.
fn ref_option_ref(cx: &mut Cx) {
    let def = cx.def(cx.d);
    if def.node == 0 || cx.from_macro(def.ast) || matches!(def.kind, K::Mod | K::Impl | K::Trait) {
        return;
    }
    let ast = cx.ast(def.ast);
    let mut found = vec![];
    syntax::walk(ast, def.node, &mut |x| {
        let n = ast.nodes[x as usize];
        if n.kind == K::Ref {
            let path = ast.nodes[n.a as usize];
            if path.kind == K::Path
                && let Some(&last) = ast.list(path.a).last()
                && let segment = ast.nodes[last as usize]
                && cx.text_or(def.ast, segment.tok) == "Option"
                && segment.a != 0
                && let &[arg] = ast.list(segment.a)
                && ast.nodes[arg as usize].kind == K::Ref
            {
                found.push(x);
            }
        }
        x == def.node || !matches!(n.kind, K::Fn | K::Struct | K::Enum | K::Const | K::Static)
    });
    for x in found {
        cx.emit(&REF_OPTION_REF, (def.ast, x), "since `&` implements the `Copy` trait, `&Option<&T>` can be simplified to `Option<&T>`", vec![]);
    }
}

fn ne_impl(cx: &mut Cx) {
    let def = cx.def(cx.d);
    let parent = cx.def(def.parent);
    if def.kind != K::Fn || parent.kind != K::Impl || cx.name(cx.d) != "ne" || cx.from_macro(def.ast) {
        return;
    }
    let of = cx.low.c.implementation(def.parent);
    if of.of.as_ref().is_some_and(|t| cx.name(t.0) == "PartialEq" && cx.crate_of(t.0) == "core") {
        cx.emit(&NE_IMPL, (def.ast, def.node), "re-implementing `PartialEq::ne` is unnecessary", vec![]);
    }
}

/// `1.0_f64.round()`
fn rounding(cx: &mut Cx) {
    let Some((a, nodes)) = body_nodes(cx) else { return };
    let ast = cx.ast(a);
    for x in nodes {
        let n = ast.nodes[x as usize];
        if n.kind != K::Method || ast.nodes[n.a as usize].kind != K::Literal || ast.tokens.from(n.tok) != 0 {
            continue;
        }
        let name = cx.text_or(a, n.tok);
        if !matches!(name, "ceil" | "floor" | "round") {
            continue;
        }
        let value = tokens(cx, a, n.a);
        let digits = value.first().map_or("", |t| t.1).split('f').next().unwrap_or("").replace('_', "");
        if digits.contains('.') && digits.parse::<f64>().is_ok_and(|v| v.fract() == 0.0) {
            cx.emit(&ROUNDING, (a, n.a), format!("used the `{name}` method with a whole number float"), vec![]);
        }
    }
}
