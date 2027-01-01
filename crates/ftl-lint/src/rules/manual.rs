//! `manual_clamp`, `manual_slice_size_calculation` and `manual_checked_ops`: what there is a method for.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, P, Stmt, Tree};
use ftl_types::ty::Kind;

use crate::{Cx, Group, Lint, MethodOf, NOWHERE, Pass, Rule, lint, syntax};

static MANUAL_CLAMP: Lint = lint("clippy::manual_clamp", Group::Complexity);
static MANUAL_SLICE_SIZE: Lint = lint("clippy::manual_slice_size_calculation", Group::Complexity);
static MANUAL_CHECKED_OPS: Lint = lint("clippy::manual_checked_ops", Group::Complexity);

pub static RULES: &[Rule] = &[Rule { lints: &[&MANUAL_CLAMP, &MANUAL_SLICE_SIZE, &MANUAL_CHECKED_OPS], pass: Pass::Body(manual) }];

fn place(cx: &Cx, tree: &Tree, x: Id) -> Option<(u32, u32)> {
    let (a, node) = tree.spans[x as usize];
    (node != 0 && !cx.from_macro(a) && cx.ast(a).tokens.from(cx.ast(a).nodes[node as usize].tok) == 0).then_some((a, node))
}

fn say(cx: &mut Cx, lint: &'static Lint, at: (u32, u32), text: &str, help: &str) {
    let ast = cx.ast(at.0);
    let mut tok = syntax::first_token(ast, at.1);
    // Parentheses around the whole are part of where clippy shows it.
    if ast.nodes.iter().any(|n| n.kind == K::Paren && n.a == at.1) {
        tok -= 1;
    }
    cx.emit_at(lint, at, tok, text, vec![(NOWHERE, help.into())]);
}

/// The `min` or `max` of the standard library that a call is, its receiver and its bound.
fn min_max<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, x: Id) -> Option<(&'a str, Id, Id)> {
    let E::Call(f, args) = &tree.exprs[x as usize].e else { return None };
    let &[value, bound] = &args[..] else { return None };
    let d = cx.called(tree, *f)?;
    let name = cx.name(d);
    if !matches!(name, "min" | "max") {
        return None;
    }
    let standard = match cx.method_of(d)? {
        MethodOf::Trait(t, c) => t == "Ord" && c == "core",
        MethodOf::Type(t) => matches!(cx.kind(t), Kind::Prim(_)),
    };
    standard.then_some((name, value, bound))
}

/// A bound that is known before the program runs.
fn fixed(tree: &Tree, x: Id) -> bool {
    match &tree.exprs[x as usize].e {
        E::Int(_) | E::Float(_) | E::Const(..) => true,
        E::Neg(y) => fixed(tree, *y),
        _ => false,
    }
}

fn literal(tree: &Tree, x: Id) -> Option<f64> {
    match &tree.exprs[x as usize].e {
        E::Int(n) => Some(n.get() as f64),
        E::Float(d) => d.replace('_', "").trim_end_matches("f32").trim_end_matches("f64").parse().ok(),
        E::Neg(y) => literal(tree, *y).map(|v| -v),
        _ => None,
    }
}

/// The argument of `size_of::<T>()`.
fn size_of_call(cx: &mut Cx, tree: &Tree, x: Id) -> Option<ftl_types::ty::Ty> {
    let E::Call(f, args) = &tree.exprs[x as usize].e else { return None };
    let d = cx.called(tree, *f)?;
    let Kind::FnDef(_, list) = cx.kind(tree.exprs[*f as usize].ty) else { return None };
    (args.is_empty() && cx.name(d) == "size_of" && cx.crate_of(d) == "core").then(|| cx.low.c.t.get(list).first().copied())?
}

/// Whether an expression is the length of a slice of `element`, itself or through a `let`.
fn slice_len(cx: &mut Cx, tree: &Tree, x: Id, element: ftl_types::ty::Ty) -> bool {
    match &tree.exprs[x as usize].e {
        E::Call(f, args) => {
            let (Some(d), &[of]) = (cx.called(tree, *f), &args[..]) else { return false };
            let ty = cx.peel(tree.exprs[of as usize].ty);
            cx.name(d) == "len" && cx.crate_of(d) == "core" && matches!(cx.kind(ty), Kind::Slice(e) if e == element)
        }
        E::Local(l) => {
            let value = tree.exprs.iter().find_map(|e| {
                let E::Block(stmts, _) = &e.e else { return None };
                stmts.iter().find_map(|s| match s {
                    Stmt::Let(p, Some(v), None) if matches!(tree.pats[*p as usize].p, P::Bind(b, ..) if b == *l) => Some(*v),
                    _ => None,
                })
            });
            value.is_some_and(|v| !matches!(tree.exprs[v as usize].e, E::Local(_)) && slice_len(cx, tree, v, element))
        }
        _ => false,
    }
}

/// Whether two expressions read the same place, which reading does not change.
fn same(tree: &Tree, x: Id, y: Id) -> bool {
    match (&tree.exprs[x as usize].e, &tree.exprs[y as usize].e) {
        (E::Local(a), E::Local(b)) => a == b,
        (E::Field(a, i), E::Field(b, j)) => i == j && same(tree, *a, *b),
        (E::Index(a, i), E::Index(b, j)) => same(tree, *a, *b) && same(tree, *i, *j),
        (E::Deref(a), E::Deref(b)) => same(tree, *a, *b),
        (E::Int(a), E::Int(b)) => a.get() == b.get(),
        _ => false,
    }
}

/// What a `b == 0` or so guards is a division by `b`, before `b` is used otherwise.
fn divides(cx: &mut Cx, tree: &Tree, block: Id, divisor: Id) -> bool {
    // In the order of the source, which the syntax has.
    let Some((a, node)) = place(cx, tree, block) else { return false };
    let Some((_, wanted)) = place(cx, tree, divisor) else { return false };
    let ast = cx.ast(a);
    let s = cx.low.c.r.s;
    let wanted = syntax::snippet(s, a, wanted);
    let mut first = None;
    syntax::walk(ast, node, &mut |x| {
        let n = ast.nodes[x as usize];
        if first.is_some() || n.kind == K::Closure {
            return false;
        }
        if (n.kind == K::Div || n.kind == K::AssignOp && ast.tokens.kind[n.tok as usize] == b'/') && syntax::snippet(s, a, n.b) == wanted {
            first = Some(true);
        } else if matches!(n.kind, K::Path | K::FieldOf | K::Index) && syntax::snippet(s, a, x) == wanted {
            first = Some(false);
        }
        first.is_none()
    });
    first == Some(true)
}

fn manual(cx: &mut Cx, tree: &Tree) {
    for x in 0..tree.exprs.len() as Id {
        match &tree.exprs[x as usize].e {
            E::Call(..) => {
                let Some((name, inner, bound)) = min_max(cx, tree, x) else { continue };
                let Some((other, _, first)) = min_max(cx, tree, inner) else { continue };
                if name == other || !fixed(tree, bound) || !fixed(tree, first) {
                    continue;
                }
                let (low, high) = if name == "max" { (bound, first) } else { (first, bound) };
                // Bounds the wrong way round are another lint.
                if matches!((literal(tree, low), literal(tree, high)), (Some(l), Some(h)) if l > h) {
                    continue;
                }
                if let Some(at) = place(cx, tree, x) {
                    say(cx, &MANUAL_CLAMP, at, "clamp-like pattern without using clamp function", "help: replace with clamp");
                }
            }
            E::Bin(K::Mul, a, b) => {
                let (a, b) = (*a, *b);
                let found = [(a, b), (b, a)].into_iter().any(|(len, size)| size_of_call(cx, tree, size).is_some_and(|t| slice_len(cx, tree, len, t)));
                if found && let Some(at) = place(cx, tree, x) {
                    say(cx, &MANUAL_SLICE_SIZE, at, "manual slice size calculation", "help: try `std::mem::size_of_val`");
                }
            }
            E::If(c, then, other) => {
                let E::Bin(op, l, r) = tree.exprs[*c as usize].e else { continue };
                let zero = |y: Id| matches!(&tree.exprs[y as usize].e, E::Int(n) if n.get() == 0);
                let (divisor, branch) = match op {
                    K::Ne | K::Lt if zero(l) => (r, Some(*then)),
                    K::Ne | K::Gt if zero(r) => (l, Some(*then)),
                    K::Eq if zero(l) => (r, *other),
                    K::Eq if zero(r) => (l, *other),
                    _ => continue,
                };
                let unsigned = matches!(cx.kind(tree.exprs[divisor as usize].ty), Kind::Prim(9..=14));
                let Some(branch) = branch else { continue };
                if unsigned
                    && same(tree, divisor, divisor)
                    && matches!(tree.exprs[branch as usize].e, E::Block(..))
                    && divides(cx, tree, branch, divisor)
                    && let Some(at) = place(cx, tree, *c)
                {
                    say(cx, &MANUAL_CHECKED_OPS, at, "manual checked division", "help: consider using `checked_div`");
                }
            }
            _ => {}
        }
    }
}
