//! More of `mutil`.


use ftl_syntax::Kind as K;
use ftl_types::tree::{By, E, Id, P, Pid, Tree};
use ftl_types::ty::Kind;

use crate::Cx;
use crate::rules::mutil::*;

/// The parameters and the body, without blocks around it, of a closure.
pub fn closure(cx: &Cx, tree: &Tree, x: Id) -> Option<(Vec<Pid>, Id)> {
    let E::Closure(n) = tree.exprs[strip(tree, x) as usize].e else { return None };
    let c = &cx.low.c.closures[n as usize];
    Some((c.pats.clone(), peel_block(tree, c.body)))
}

/// The local that a pattern only binds by value.
pub fn pat_local(tree: &Tree, p: Pid) -> Option<u32> {
    match tree.pats[p as usize].p {
        P::Bind(l, By::Value, None) => Some(l),
        _ => None,
    }
}

/// The local that an expression is, also behind steps that are added.
pub fn local(tree: &Tree, x: Id) -> Option<u32> {
    match tree.exprs[strip(tree, x) as usize].e {
        E::Local(l) => Some(l),
        _ => None,
    }
}

/// Whether `x` is the closure that returns its only parameter, or `std::convert::identity`.
pub fn is_identity(cx: &Cx, tree: &Tree, x: Id) -> bool {
    let x = strip(tree, x);
    match tree.exprs[x as usize].e {
        E::Fn => match cx.kind(ty(tree, x)) {
            Kind::FnDef(d, _) => std_name(cx, d) == "identity",
            _ => false,
        },
        _ => {
            let Some((pats, mut body)) = closure(cx, tree, x) else { return false };
            if let [p] = pats[..] {
                body = without_never(tree, body);
                if let E::Return(Some(v)) = tree.exprs[body as usize].e {
                    body = v;
                }
                body = without_never(tree, body);
                if let E::Block(ref stmts, None) = tree.exprs[body as usize].e
                    && let [ftl_types::tree::Stmt::Expr(r)] = stmts[..]
                    && let E::Return(Some(v)) = tree.exprs[without_never(tree, r) as usize].e
                {
                    body = v;
                }
                return tree.pats[p as usize].ty == ty(tree, body) && same_as_pat(cx, tree, p, body);
            }
            false
        }
    }
}

/// `(a, b)` of `|(a, b)| (a, b)`, and the same for structs and arrays.
pub(super) fn same_as_pat(cx: &Cx, tree: &Tree, p: Pid, x: Id) -> bool {
    let x = peel_block(tree, x);
    match (&tree.pats[p as usize].p, &tree.exprs[x as usize].e) {
        (P::Bind(l, By::Value, None), E::Local(m)) => l == m,
        (P::Tuple(ps), E::Tuple(xs)) => {
            let whole = matches!(cx.kind(tree.pats[p as usize].ty), Kind::Tuple(l) if l.1 as usize == ps.len());
            whole && ps.len() == xs.len() && ps.iter().zip(xs.iter()).all(|(p, &x)| same_as_pat(cx, tree, p.1, x))
        }
        (P::Slice(ps, None, rest), E::Array(xs)) => {
            rest.is_empty() && ps.len() == xs.len() && ps.iter().zip(xs.iter()).all(|(&p, &x)| same_as_pat(cx, tree, p, x))
        }
        (P::Adt(d, ps), E::Adt(e, fs, None)) => {
            d == e && ps.len() == fs.len() && ps.iter().all(|p| fs.iter().any(|f| f.0 == p.0 && same_as_pat(cx, tree, p.1, f.1)))
        }
        (P::Adt(d, ps), E::Call(f, xs)) => {
            cx.called(tree, *f) == Some(*d) && ps.len() == xs.len() && ps.iter().all(|p| same_as_pat(cx, tree, p.1, xs[p.0 as usize]))
        }
        _ => false,
    }
}

/// The expression without the step that turns a `!` into another type.
pub(super) fn without_never(tree: &Tree, mut x: Id) -> Id {
    while let E::Never(y) = tree.exprs[x as usize].e {
        x = y;
    }
    x
}

/// Whether an expression is written the same, which for what has no side effects is the same value.
pub fn same(cx: &Cx, tree: &Tree, a: Id, b: Id) -> bool {
    let (ta, tb) = (text(cx, tree, a), text(cx, tree, b));
    ta != ".." && ta == tb && ty(tree, a) == ty(tree, b)
}

/// The same as `each` without the closures.
pub fn each_own(cx: &Cx, tree: &Tree, x: Id, f: &mut dyn FnMut(Id)) {
    let mut inside = vec![];
    each(cx, tree, x, &mut |y| {
        if let E::Closure(n) = tree.exprs[y as usize].e {
            inside.push(cx.low.c.closures[n as usize].body);
        }
    });
    let mut hidden = std::collections::HashSet::new();
    for b in inside {
        each(cx, tree, b, &mut |y| _ = hidden.insert(y));
    }
    each(cx, tree, x, &mut |y| {
        if !hidden.contains(&y) {
            f(y)
        }
    });
}

/// All expressions of `x`, itself first; closures are entered.
pub fn each(cx: &Cx, tree: &Tree, x: Id, f: &mut dyn FnMut(Id)) {
    f(x);
    let mut go = |y: Id| each(cx, tree, y, f);
    use ftl_types::tree::Stmt;
    match &tree.exprs[x as usize].e {
        E::Adt(_, l, base) => {
            l.iter().for_each(|y| go(y.1));
            base.iter().for_each(|&y| go(y));
        }
        E::Tuple(l) | E::Array(l) => l.iter().for_each(|&y| go(y)),
        E::Call(f, l) | E::CallTrait(_, f, l) => std::iter::once(f).chain(l.iter()).for_each(|&y| go(y)),
        E::Block(stmts, end) => {
            for s in stmts {
                match s {
                    Stmt::Let(_, v, other) => v.iter().chain(other).for_each(|&y| go(y)),
                    Stmt::Super(_, v) => v.iter().for_each(|&y| go(y)),
                    Stmt::Expr(y) => go(*y),
                }
            }
            end.iter().for_each(|&y| go(y));
        }
        E::Match(y, arms) => {
            go(*y);
            arms.iter().for_each(|a| a.1.iter().chain([&a.2]).for_each(|&y| go(y)));
        }
        E::Index(a, b) | E::OverIndex(a, b) | E::Bin(_, a, b) | E::And(a, b) | E::Or(a, b) | E::Assign(a, b) | E::AssignOp(_, a, b) | E::While(_, a, b) => {
            go(*a);
            go(*b);
        }
        E::If(a, b, c) => {
            go(*a);
            go(*b);
            c.iter().for_each(|&y| go(y));
        }
        E::For(_, _, a, _, b) => {
            go(*a);
            go(*b);
        }
        E::Closure(n) => go(cx.low.c.closures[*n as usize].body),
        E::Format(f) => f.args.iter().for_each(|&y| go(y)),
        E::Await(y) | E::Repeat(y) | E::Field(y, _) | E::Deref(y) | E::OverDeref(y) | E::Ref(_, y) | E::Raw(_, y) | E::Neg(y) | E::Not(y)
        | E::Let(_, y) | E::Cast(y) | E::Coerce(y) | E::Never(y) | E::Ahead(y) | E::Loop(_, y) | E::Labeled(_, y) | E::Try(y, ..) => go(*y),
        E::Break(_, y) | E::Return(y) | E::Panic(y) => y.iter().for_each(|&y| go(y)),
        _ => {}
    }
}

pub fn uses_local(cx: &Cx, tree: &Tree, x: Id, l: u32) -> bool {
    let mut found = false;
    each(cx, tree, x, &mut |y| found |= matches!(tree.exprs[y as usize].e, E::Local(m) if m == l));
    found
}

/// Whether a value may be computed twice or not at all: no call, no assignment, no jump.
pub fn pure(cx: &Cx, tree: &Tree, x: Id) -> bool {
    let mut pure = true;
    each(cx, tree, x, &mut |y| {
        pure &= !matches!(
            tree.exprs[y as usize].e,
            E::Call(..) | E::CallTrait(..) | E::Assign(..) | E::AssignOp(..) | E::Break(..) | E::Continue(_) | E::Return(_) | E::Try(..) | E::Panic(_)
                | E::Await(_) | E::Format(_) | E::Block(..)
        )
    });
    pure
}

pub fn msrv(cx: &Cx, major: u32, minor: u32) -> bool {
    cx.msrv_is(major, minor)
}

/// The variant or struct that `x` builds with its fields, as `Some(a)` or `None`: its name if of the standard library.
pub fn ctor<'a>(cx: &Cx<'_, 'a>, tree: &Tree, x: Id) -> Option<(&'a str, Vec<Id>)> {
    let x = peel_block(tree, x);
    match tree.exprs[x as usize].e {
        E::Adt(d, ref fields, None) => Some((std_name(cx, d), fields.iter().map(|f| f.1).collect())),
        E::Call(f, ref args) => {
            let d = cx.called(tree, f)?;
            matches!(cx.def(d).kind, K::Struct | K::Variant).then(|| (std_name(cx, d), args.to_vec()))
        }
        _ => None,
    }
}

/// `Some`, `Ok` or `Err` written as a function, as in `.map(Some)`.
pub fn ctor_fn<'a>(cx: &Cx<'_, 'a>, tree: &Tree, x: Id) -> &'a str {
    let x = strip(tree, x);
    match (&tree.exprs[x as usize].e, cx.kind(ty(tree, x))) {
        (E::Fn, Kind::FnDef(d, _)) if matches!(cx.def(d).kind, K::Struct | K::Variant) => std_name(cx, d),
        _ => "",
    }
}

pub static RULES: &[crate::Rule] = &[];
