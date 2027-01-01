//! `question_mark`: `?` written out.

use ftl_syntax::Kind as K;
use ftl_syntax::parse::qual;
use ftl_types::tree::{By, E, Id, P, Pid, Stmt, Tree};
use ftl_types::ty::Kind;

use super::bcommon::{commented, node, peel, place, std_variant, variant_of};
use crate::{Cx, Group, Lint, Pass, Rule, lint, parents};

static QUESTION_MARK: Lint = lint("clippy::question_mark", Group::Style);

pub static RULES: &[Rule] = &[Rule { lints: &[&QUESTION_MARK], pass: Pass::Body(question_mark) }];

/// `Option` or `Result`, if the type is one of them itself.
fn kind_of<'a>(cx: &Cx<'_, 'a>, tree: &Tree, x: Id) -> Option<&'a str> {
    match cx.adt(tree.exprs[x as usize].ty) {
        Some((n @ ("Option" | "Result"), "core")) => Some(n),
        _ => None,
    }
}

/// The value of `return value` alone in a block.
fn returned(tree: &Tree, x: Id) -> Option<Id> {
    match tree.exprs[peel(tree, x, true) as usize].e {
        E::Return(v) => v,
        _ => None,
    }
}

fn is_none(cx: &Cx, tree: &Tree, x: Id) -> bool {
    std_variant(cx, tree, x).is_some_and(|v| v.0 == "None")
}

/// A pattern of a variant of the library with at most one value.
fn pattern<'a>(cx: &Cx<'_, 'a>, tree: &Tree, p: Pid) -> Option<(&'a str, Option<Pid>)> {
    let P::Adt(d, ref fields) = tree.pats[p as usize].p else { return None };
    let (of, name) = variant_of(cx, d)?;
    (matches!(of, "Option" | "Result") && fields.len() <= 1).then(|| (name, fields.first().map(|f| f.1)))
}

/// The local of a plain binding, by value.
fn binding(tree: &Tree, p: Option<Pid>) -> Option<u32> {
    match tree.pats[p? as usize].p {
        P::Bind(l, By::Value, None) => Some(l),
        _ => None,
    }
}

fn local(tree: &Tree, x: Id) -> Option<u32> {
    match tree.exprs[x as usize].e {
        E::Local(l) => Some(l),
        _ => None,
    }
}

/// `None => return None`, or `Err(e) => return Err(e)` and `return Err(e.into())`.
fn leaves(cx: &mut Cx, tree: &Tree, mode: &str, pat: Pid, body: Id) -> bool {
    let Some((name, inner)) = pattern(cx, tree, pat) else { return false };
    let Some(value) = returned(tree, body) else { return false };
    if mode == "Option" {
        return name == "None" && is_none(cx, tree, value);
    }
    let Some(bound) = binding(tree, inner) else { return false };
    let Some(("Err", args)) = std_variant(cx, tree, value) else { return false };
    let [arg] = args[..] else { return false };
    name == "Err"
        && match &tree.exprs[arg as usize].e {
            E::Local(l) => *l == bound,
            E::Call(f, into) => {
                into.len() == 1 && local(tree, into[0]) == Some(bound) && cx.called(tree, *f).is_some_and(|d| cx.name(d) == "into")
            }
            _ => false,
        }
}

/// Enough of `Copy`: what a use does not take away.
fn copies(cx: &Cx, t: ftl_types::ty::Ty) -> bool {
    match cx.kind(t) {
        Kind::Ref(false, _) | Kind::Prim(_) | Kind::Ptr(..) => true,
        Kind::Adt(_, args) if matches!(cx.adt(t), Some(("Option" | "Result", "core"))) => cx.low.c.t.get(args).iter().all(|&a| copies(cx, a)),
        Kind::Tuple(l) => cx.low.c.t.get(l).iter().all(|&a| copies(cx, a)),
        _ => false,
    }
}

/// `Some(x) => ..` or `Ok(x) => ..`, with whatever is done with `x`.
fn unwraps(cx: &Cx, tree: &Tree, mode: &str, pat: Pid) -> bool {
    let happy = if mode == "Option" { "Some" } else { "Ok" };
    pattern(cx, tree, pat).is_some_and(|(name, inner)| name == happy && binding(tree, inner).is_some())
}

fn const_fn(cx: &Cx) -> bool {
    cx.def(cx.d).kind == K::Fn && cx.parts(cx.d)[5] & qual::CONST != 0
}

fn question_mark(cx: &mut Cx, tree: &Tree) {
    let def = cx.def(cx.d);
    if def.kind != K::Fn || def.node == 0 || const_fn(cx) {
        return;
    }
    // Nor where `?` means something else, is asked not to be used, or may be too new.
    let text = crate::syntax::snippet(cx.low.c.r.s, def.ast, def.node);
    if text.contains("try {") || text.contains("question_mark_used") || !cx.msrv_is(1, 13) {
        return;
    }
    // The type of the error of a closure may only be known without `?`.
    let closures = tree.exprs.iter().any(|x| matches!(x.e, E::Closure(_)));
    let mut up = None;
    for k in 0..tree.exprs.len() as Id {
        let at = tree.spans[k as usize];
        if cx.from_macro(at.0) {
            continue;
        }
        let what = node(cx, tree, k).1.kind;
        match tree.exprs[k as usize].e {
            E::Match(scrut, ref arms) if what == K::Match && arms.len() == 2 => {
                let Some(mode) = kind_of(cx, tree, scrut) else { continue };
                if arms.iter().any(|a| a.1.is_some()) || commented_cfg(cx, at) || mode == "Result" && closures {
                    continue;
                }
                let (a, b) = ((arms[0].0, arms[0].2), (arms[1].0, arms[1].2));
                // `return none!()` is left as it is.
                if crate::syntax::snippet(cx.low.c.r.s, at.0, at.1).contains("!(") {
                    continue;
                }
                if unwraps(cx, tree, mode, a.0) && leaves(cx, tree, mode, b.0, b.1)
                    || unwraps(cx, tree, mode, b.0) && leaves(cx, tree, mode, a.0, a.1)
                {
                    cx.emit(&QUESTION_MARK, at, "this `match` expression can be replaced with `?`", vec![]);
                }
            }
            E::If(cond, then, other) if what == K::If => {
                let up = up.get_or_insert_with(|| parents(tree));
                let outer = up[k as usize];
                let is_else = outer != Id::MAX && matches!(tree.exprs[outer as usize].e, E::If(_, _, Some(e)) if e == k);
                if if_form(cx, tree, k, cond, then, other, is_else, closures) {
                    cx.emit(&QUESTION_MARK, at, "this block may be rewritten with the `?` operator", vec![]);
                }
            }
            E::Block(ref stmts, _) => {
                for s in stmts.iter() {
                    let &Stmt::Let(pat, Some(init), Some(other)) = s else { continue };
                    let_else(cx, tree, pat, init, other);
                }
            }
            _ => {}
        }
    }
}

fn commented_cfg(cx: &Cx, at: (u32, u32)) -> bool {
    crate::syntax::snippet(cx.low.c.r.s, at.0, at.1).contains("cfg")
}

#[allow(clippy::too_many_arguments)]
fn if_form(cx: &mut Cx, tree: &Tree, whole: Id, cond: Id, then: Id, other: Option<Id>, is_else: bool, closures: bool) -> bool {
    match tree.exprs[cond as usize].e {
        // `if x.is_none() { return None; }`
        E::Call(f, ref args) if args.len() == 1 && !is_else => {
            let Some(d) = cx.called(tree, f) else { return false };
            let name = cx.name(d);
            if !matches!(name, "is_none" | "is_err") || node(cx, tree, cond).1.kind != K::Method {
                return false;
            }
            let mut x = args[0];
            while let E::Ref(false, y) = tree.exprs[x as usize].e {
                x = y;
            }
            let Some(mode) = kind_of(cx, tree, x) else { return false };
            let value = match tree.exprs[peel(tree, then, true) as usize].e {
                E::Return(v) => v,
                // A bare `None` is the value of the block.
                _ if other.is_some() => Some(peel(tree, then, true)),
                _ => None,
            };
            let Some(value) = value else { return false };
            if cx.from_macro(tree.spans[value as usize].0) || mode == "Result" && closures {
                return false;
            }
            let fits = match mode {
                "Option" => name == "is_none" && is_none(cx, tree, value),
                _ => name == "is_err" && local(tree, value).is_some() && local(tree, value) == local(tree, x),
            };
            fits && match other {
                None => true,
                Some(e) => {
                    let e = peel(tree, e, false);
                    let ((a, m), (b, n)) = (tree.spans[e as usize], tree.spans[x as usize]);
                    super::bcommon::tokens(cx, a, m) == super::bcommon::tokens(cx, b, n)
                }
            }
        }
        // `if let Some(v) = x { .. } else { return None }`
        E::Let(pat, scrut) => {
            let Some(mode) = kind_of(cx, tree, scrut) else { return false };
            let Some((name, inner)) = pattern(cx, tree, pat) else { return false };
            let Some(bound) = binding(tree, inner) else { return false };
            let back = |v: Id| is_err_of(cx, tree, v, bound) || local(tree, v).is_some() && local(tree, v) == local(tree, scrut);
            let fits = match (mode, name) {
                ("Option", "Some") => other.and_then(|e| returned(tree, e)).is_some_and(|v| is_none(cx, tree, v)),
                ("Result", "Ok") => !closures && other.and_then(|e| returned(tree, e)).is_some_and(back),
                ("Result", "Err") => !closures && other.is_none() && returned(tree, then).is_some_and(back),
                _ => false,
            };
            // What is moved may be used later.
            let copy = copies(cx, tree.exprs[scrut as usize].ty);
            let moved = !copy && local(tree, scrut).is_some_and(|l| tree.exprs[whole as usize + 1..].iter().any(|e| matches!(e.e, E::Local(x) if x == l)));
            fits && !moved
        }
        _ => false,
    }
}

/// `Err(name)` with the name of the binding, whichever it is of.
fn is_err_of(cx: &Cx, tree: &Tree, value: Id, bound: u32) -> bool {
    let Some(("Err", args)) = std_variant(cx, tree, value) else { return false };
    let [arg] = args[..] else { return false };
    local(tree, arg) == Some(bound)
}

/// `let Some(x) = y else { return None };`
fn let_else(cx: &mut Cx, tree: &Tree, pat: Pid, init: Id, other: Id) {
    let Some(("Some", Some(inner))) = pattern(cx, tree, pat) else { return };
    // What may not match would still need the `else`.
    if !irrefutable(cx, tree, inner) || kind_of(cx, tree, init) != Some("Option") || place(tree, init).is_some_and(|_| matches!(tree.exprs[init as usize].e, E::Ref(..))) {
        return;
    }
    if !returned(tree, other).is_some_and(|v| is_none(cx, tree, v)) {
        return;
    }
    let ((a, p), (b, e)) = (tree.pat_spans[pat as usize], tree.spans[other as usize]);
    if a != b || cx.from_macro(a) || commented(cx, b, e) {
        return;
    }
    // `let` is before the pattern.
    let mut tok = super::bcommon::span(cx, a, p).0;
    while tok > 0 && cx.text_or(a, tok as u32) != "let" {
        tok -= 1;
    }
    let at = super::bcommon::let_at(cx, a, tok as u32);
    cx.emit(&QUESTION_MARK, at, "this `let...else` may be rewritten with the `?` operator", vec![]);
}

fn irrefutable(cx: &Cx, tree: &Tree, p: Pid) -> bool {
    match tree.pats[p as usize].p {
        P::Wild => true,
        P::Bind(_, _, sub) => sub.is_none_or(|s| irrefutable(cx, tree, s)),
        P::Tuple(ref l) => l.iter().all(|f| irrefutable(cx, tree, f.1)),
        P::Adt(d, ref l) => cx.def(d).kind == K::Struct && l.iter().all(|f| irrefutable(cx, tree, f.1)),
        P::Deref(s) => irrefutable(cx, tree, s),
        _ => false,
    }
}
