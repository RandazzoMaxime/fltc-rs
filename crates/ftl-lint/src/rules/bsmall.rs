//! Small things that can be written without what they are written with.

use std::collections::HashMap;

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::Kind;

use super::bcommon::{between, body_nodes, peel, span, std_variant, tokens, upward};
use crate::{Cx, Group, Lint, MethodOf, Pass, Rule, lint};

static NEEDLESS_ELSE: Lint = lint("clippy::needless_else", Group::Style);
static EQ_NONE: Lint = lint("clippy::partialeq_to_none", Group::Style);
static DIGIT: Lint = lint("clippy::to_digit_is_some", Group::Style);
static ZERO_DIV: Lint = lint("clippy::zero_divided_by_zero", Group::Complexity);
static QUESTION: Lint = lint("clippy::needless_question_mark", Group::Complexity);
static ADDROF: Lint = lint("clippy::deref_addrof", Group::Complexity);

pub static RULES: &[Rule] = &[
    Rule { lints: &[&NEEDLESS_ELSE, &ZERO_DIV, &ADDROF], pass: Pass::Item(written) },
    Rule { lints: &[&EQ_NONE, &DIGIT, &QUESTION], pass: Pass::Body(typed) },
];

fn unparen(cx: &Cx, a: u32, mut x: u32) -> u32 {
    while cx.ast(a).nodes[x as usize].kind == K::Paren {
        x = cx.ast(a).nodes[x as usize].a;
    }
    x
}

/// The outermost parentheses around a node, or the node itself.
fn above(cx: &Cx, a: u32, up: &HashMap<u32, u32>, mut x: u32) -> u32 {
    while let Some(&p) = up.get(&x)
        && cx.ast(a).nodes[p as usize].kind == K::Paren
    {
        x = p;
    }
    x
}

fn written(cx: &mut Cx) {
    let Some((a, nodes)) = body_nodes(cx) else { return };
    let ast = cx.ast(a);
    let up = upward(cx, a, cx.parts(cx.d)[if cx.def(cx.d).kind == K::Fn { 4 } else if cx.def(cx.d).kind == K::Const { 3 } else { 2 }]);
    for x in nodes {
        let n = ast.nodes[x as usize];
        if ast.tokens.from(n.tok) != 0 {
            continue;
        }
        match n.kind {
            K::If => {
                let &[_, then, other] = ast.list(n.a) else { continue };
                if other == 0 || ast.nodes[other as usize].kind != K::Block || !ast.list(ast.nodes[other as usize].a).is_empty() {
                    continue;
                }
                let (end, last) = (span(cx, a, then).1, span(cx, a, other).1);
                let rest = between(cx, a, end, last);
                if !rest.contains(['/', '#']) && cx.text_or(a, end as u32 + 1) == "else" {
                    let at = (u32::MAX, cx.low.c.r.s.token_at(a, end as u32 + 1));
                    cx.emit(&NEEDLESS_ELSE, at, "this `else` branch is empty", vec![]);
                }
            }
            K::Div => {
                let zero = |y: u32| {
                    let y = unparen(cx, a, y);
                    ast.nodes[y as usize].kind == K::Literal && {
                        let t = tokens(cx, a, y);
                        matches!(t.first().map(|t| t.1.trim_end_matches("f32").trim_end_matches("f64").trim_end_matches('_')), Some("0.0" | "0."))
                    }
                };
                if zero(n.a) && zero(n.b) {
                    cx.emit(&ZERO_DIV, (a, x), "constant division of `0.0` with `0.0` will always result in NaN", vec![]);
                }
            }
            K::Deref => {
                let inner = unparen(cx, a, n.a);
                let r = ast.nodes[inner as usize];
                // `(*&mut x.0).1 = ..` needs what is there.
                let used = r.kind == K::RefMut && up.get(&above(cx, a, &up, x)).is_some_and(|&p| matches!(ast.nodes[p as usize].kind, K::FieldOf));
                if matches!(r.kind, K::Ref | K::RefMut) && ast.nodes[r.a as usize].kind != K::ArrayExpr && !used {
                    cx.emit(&ADDROF, (a, x), "immediately dereferencing a reference", vec![]);
                }
            }
            _ => {}
        }
    }
}

fn typed(cx: &mut Cx, tree: &Tree) {
    let Some((a, nodes)) = body_nodes(cx) else { return };
    let ast = cx.ast(a);
    // The expression of each node: the outermost, which comes last.
    let exprs: HashMap<u32, Id> = tree.spans.iter().enumerate().filter(|s| s.1.0 == a).map(|(k, s)| (s.1, k as Id)).collect();
    let type_of = |x: u32| exprs.get(&x).map(|&k| tree.exprs[k as usize].ty);
    let def = cx.def(cx.d);
    let constant = def.kind != K::Fn || cx.parts(cx.d)[5] & ftl_syntax::parse::qual::CONST != 0;
    for &x in &nodes {
        let n = ast.nodes[x as usize];
        if ast.tokens.from(n.tok) != 0 {
            continue;
        }
        match n.kind {
            K::Eq | K::Ne => {
                let none = |cx: &Cx, y: u32| {
                    let mut y = unparen(cx, a, y);
                    while ast.nodes[y as usize].kind == K::Ref {
                        y = ast.nodes[y as usize].a;
                    }
                    let t = tokens(cx, a, y);
                    ast.nodes[y as usize].kind == K::Path && t.last().is_some_and(|t| t.1 == "None")
                };
                let option = |cx: &Cx, y: u32| type_of(y).is_some_and(|t| matches!(cx.adt(cx.peel(t)), Some(("Option", "core"))));
                let found = match (none(cx, n.a), none(cx, n.b)) {
                    (true, false) => option(cx, n.b),
                    (false, true) => option(cx, n.a),
                    _ => false,
                };
                if found {
                    cx.emit(&EQ_NONE, (a, x), "binary comparison to literal `Option::None`", vec![]);
                }
            }
            K::Method => {
                let Some(&k) = exprs.get(&x) else { continue };
                // In constants it needs a newer version.
                if !constant
                    && let Some((inner, "is_some")) = called_on(cx, tree, k)
                    && let Some((c, "to_digit")) = called_on(cx, tree, inner)
                    && matches!(cx.kind(cx.peel(tree.exprs[c as usize].ty)), Kind::Prim(p) if ftl_resolve::PRIMITIVES[p as usize] == "char")
                {
                    cx.emit(&DIGIT, (a, n.a), "use of `.to_digit(..).is_some()`", vec![]);
                }
            }
            _ => {}
        }
    }
    needless_question_mark(cx, tree);
}

/// The receiver and name of a method of the library that is called.
fn called_on<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, k: Id) -> Option<(Id, &'a str)> {
    let E::Call(f, ref args) = tree.exprs[k as usize].e else { return None };
    let (first, d) = (*args.first()?, cx.called(tree, f)?);
    let mut on = first;
    while let E::Ref(false, y) = tree.exprs[on as usize].e {
        on = y;
    }
    matches!(cx.method_of(d), Some(MethodOf::Type(_))).then(|| (on, cx.name(d))).filter(|_| matches!(cx.crate_of(d), "core" | "std"))
}

/// `Some(x?)` as the value of a function that has the type of `x`.
fn needless_question_mark(cx: &mut Cx, tree: &Tree) {
    let mut last = vec![peel(tree, tree.root, false)];
    last.extend(tree.exprs.iter().filter_map(|x| match x.e {
        E::Return(Some(v)) => Some(v),
        _ => None,
    }));
    // A closure has a value of its own.
    last.extend(tree.exprs.iter().filter_map(|x| match x.e {
        E::Closure(n) => Some(cx.low.c.closures[n as usize].body),
        _ => None,
    }));
    last.sort_unstable();
    last.dedup();
    for k in last {
        let k = peel(tree, k, false);
        let Some((name @ ("Some" | "Ok"), args)) = std_variant(cx, tree, k) else { continue };
        let [arg] = args[..] else { continue };
        let E::Try(value, ..) = tree.exprs[arg as usize].e else { continue };
        let at = tree.spans[k as usize];
        if !cx.from_macro(at.0) && tree.exprs[value as usize].ty == tree.exprs[k as usize].ty {
            cx.emit(&QUESTION, at, format!("enclosing `{name}` and `?` operator are unneeded"), vec![]);
        }
    }
}
