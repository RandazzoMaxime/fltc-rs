//! `for` loops that an iterator says better.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, P, Pid, Stmt, Tree};
use ftl_types::ty::Kind;

use crate::expr::{self, ty, written};
use crate::{Cx, Group, Lint, MethodOf, NOWHERE, Pass, Rule, lint, syntax};

static ITER_NEXT: Lint = lint("clippy::iter_next_loop", Group::Correctness);
static KV_MAP: Lint = lint("clippy::for_kv_map", Group::Style);
static SINGLE: Lint = lint("clippy::single_element_loop", Group::Complexity);
static FLATTEN: Lint = lint("clippy::manual_flatten", Group::Complexity);
static ENUMERATE: Lint = lint("clippy::unused_enumerate_index", Group::Style);

pub static RULES: &[Rule] = &[Rule { lints: &[&ITER_NEXT, &KV_MAP, &SINGLE, &FLATTEN, &ENUMERATE], pass: Pass::Body(loops) }];

fn loops(cx: &mut Cx, tree: &Tree) {
    for k in expr::walk(cx, tree).order {
        match tree.exprs[k as usize].e {
            E::For(_, pattern, it, _, body) => {
                let (a, node) = expr::at(tree, k);
                if !written(cx, tree, k) || cx.ast(a).nodes[node as usize].kind != K::For || !written(cx, tree, body) {
                    continue;
                }
                let over = expr::for_over(cx, tree, it);
                iter_next(cx, tree, over);
                kv_map(cx, tree, pattern, over, body);
                single(cx, tree, k, pattern, over, body);
                flatten(cx, tree, k, pattern, over, body);
                enumerate(cx, tree, over, pattern, body);
            }
            E::Call(f, ref args) if args.len() == 2 && expr::node(cx, tree, k) == K::Method && written(cx, tree, k) => {
                let Some(d) = cx.called(tree, f) else { continue };
                if !matches!(cx.name(d), "for_each" | "all" | "any" | "filter_map" | "find_map" | "flat_map" | "map")
                    || !matches!(cx.method_of(d), Some(MethodOf::Trait("Iterator", "core")))
                {
                    continue;
                }
                let E::Closure(n) = tree.exprs[args[1] as usize].e else { continue };
                let closure = &cx.low.c.closures[n as usize];
                let body = closure.body;
                if let &[p] = &closure.pats[..] {
                    enumerate(cx, tree, expr::unadjusted(tree, args[0]), p, body);
                }
            }
            _ => {}
        }
    }
}

/// The method that a call is of, with its receiver.
fn method<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, x: Id) -> Option<(&'a str, u32, Vec<Id>)> {
    let E::Call(f, ref args) = tree.exprs[x as usize].e else { return None };
    if expr::node(cx, tree, x) != K::Method || args.is_empty() {
        return None;
    }
    let d = cx.called(tree, f)?;
    Some((cx.name(d), d, args.to_vec()))
}

fn is_mut(cx: &Cx, tree: &Tree, p: Pid) -> bool {
    let (a, n) = tree.pat_spans[p as usize];
    let tok = cx.ast(a).nodes[n as usize].tok;
    tok > 0 && cx.text_or(a, tok - 1) == "mut"
}

fn iter_next(cx: &mut Cx, tree: &Tree, over: Id) {
    if !written(cx, tree, over) {
        return;
    }
    let Some((name, d, args)) = method(cx, tree, over) else { return };
    if name == "next" && args.len() == 1 && matches!(cx.method_of(d), Some(MethodOf::Trait("Iterator", "core"))) {
        let text = "you are iterating over `Iterator::next()` which is an Option; this will compile but is probably not what you want";
        cx.emit(&ITER_NEXT, expr::at(tree, over), text, vec![]);
    }
}

/// Whether nothing is taken from the pattern.
fn unused(cx: &Cx, tree: &Tree, p: Pid, body: Id) -> bool {
    match tree.pats[p as usize].p {
        P::Wild => true,
        P::Bind(local, _, None) => {
            let (a, n) = tree.pat_spans[p as usize];
            let n = cx.ast(a).nodes[n as usize];
            cx.text(a, n.tok).starts_with('_') && !expr::uses(cx, tree, body, local)
        }
        _ => false,
    }
}

fn kv_map(cx: &mut Cx, tree: &Tree, pattern: Pid, over: Id, body: Id) {
    let P::Tuple(ref parts) = tree.pats[expr::without_deref(tree, pattern) as usize].p else { return };
    if parts.len() != 2 {
        return;
    }
    let (first, second) = (parts[0].1, parts[1].1);
    // `&m`, `m.iter()` and a reference by itself.
    let (map, type_of) = match tree.exprs[over as usize].e {
        E::Ref(_, y) if expr::node(cx, tree, over) == K::Ref || expr::node(cx, tree, over) == K::RefMut => (y, ty(tree, over)),
        _ => match method(cx, tree, over) {
            Some(("iter" | "iter_mut", _, args)) if args.len() == 1 => (expr::unadjusted(tree, args[0]), ty(tree, args[0])),
            _ => (over, ty(tree, over)),
        },
    };
    let Kind::Ref(mutable, inner) = cx.kind(type_of) else { return };
    if !matches!(cx.adt(inner), Some(("HashMap" | "BTreeMap", "std" | "alloc"))) {
        return;
    }
    let (kind, mutable) = if unused(cx, tree, first, body) {
        ("value", mutable)
    } else if unused(cx, tree, second, body) {
        ("key", false)
    } else {
        return;
    };
    let method = if mutable { "_mut" } else { "" };
    let help = format!("help: use the corresponding method: `{}.{kind}s{method}()`", expr::snippet(cx, tree, map));
    cx.emit(&KV_MAP, expr::at(tree, over), format!("you seem to want to iterate on a map's {kind}s"), vec![(NOWHERE, help)]);
}

fn single(cx: &mut Cx, tree: &Tree, k: Id, pattern: Pid, over: Id, body: Id) {
    let array_of_one = |cx: &Cx, x: Id| match tree.exprs[expr::unadjusted(tree, x) as usize].e {
        E::Array(ref l) if l.len() == 1 && expr::node(cx, tree, expr::unadjusted(tree, x)) == K::ArrayExpr => Some(l[0]),
        _ => None,
    };
    let element = match tree.exprs[over as usize].e {
        E::Ref(_, y) if matches!(expr::node(cx, tree, over), K::Ref | K::RefMut) => match tree.exprs[y as usize].e {
            E::Array(ref l) if l.len() == 1 => Some(l[0]),
            _ => None,
        },
        E::Array(ref l) if l.len() == 1 && expr::node(cx, tree, over) == K::ArrayExpr => Some(l[0]),
        _ => match method(cx, tree, over) {
            Some(("iter" | "iter_mut" | "into_iter", _, args)) if args.len() == 1 => array_of_one(cx, args[0]),
            _ => None,
        },
    };
    let Some(element) = element else { return };
    let (a, node) = expr::at(tree, body);
    let block = cx.ast(a).nodes[node as usize];
    if block.kind == K::Block && (block.a == 0 || cx.ast(a).list(block.a).is_empty()) {
        return;
    }
    let jumps = expr::subtree(cx, tree, body).into_iter().any(|x| matches!(tree.exprs[x as usize].e, E::Break(..) | E::Continue(_)));
    if jumps {
        return;
    }
    let (ea, en) = expr::at(tree, element);
    let range = matches!(cx.ast(ea).nodes[en as usize].kind, K::Range | K::RangeInclusive);
    if range && cx.ast(ea).nodes[en as usize].a != 0 {
        let (p, element) = (cx.low.c.r.s, expr::snippet(cx, tree, element));
        let (pa, pn) = tree.pat_spans[pattern as usize];
        let text = format!("this loops only once with `{}` being `{element}`", syntax::snippet(p, pa, pn));
        let help = format!("help: did you mean to iterate over the range instead?: `{element}`");
        cx.emit(&SINGLE, expr::at(tree, over), text, vec![(NOWHERE, help)]);
    } else {
        cx.emit(&SINGLE, expr::at(tree, k), "for loop over a single element", vec![]);
    }
}

/// The one expression of a body, through blocks that only hold it.
fn only_one(tree: &Tree, mut x: Id) -> Id {
    loop {
        x = match tree.exprs[x as usize].e {
            E::Block(ref stmts, Some(y)) if stmts.is_empty() => y,
            E::Block(ref stmts, None) if stmts.len() == 1 => match stmts[0] {
                Stmt::Expr(y) => y,
                _ => return x,
            },
            E::Coerce(y) => y,
            _ => return x,
        };
    }
}

fn flatten(cx: &mut Cx, tree: &Tree, k: Id, pattern: Pid, over: Id, body: Id) {
    let P::Bind(local, _, None) = tree.pats[pattern as usize].p else { return };
    let inner = only_one(tree, body);
    let E::If(condition, then, None) = tree.exprs[inner as usize].e else {
        // `if let` without `else` may have an empty one.
        return flatten_match(cx, tree, k, local, over, inner);
    };
    let E::Let(p, value) = tree.exprs[condition as usize].e else { return };
    flatten_let(cx, tree, k, local, over, p, value, then);
}

fn flatten_match(cx: &mut Cx, tree: &Tree, k: Id, local: u32, over: Id, inner: Id) {
    let E::Match(value, ref arms) = tree.exprs[inner as usize].e else { return };
    let (a, node) = expr::at(tree, inner);
    if cx.ast(a).nodes[node as usize].kind != K::If || arms.len() != 2 {
        return;
    }
    let (p, then) = (arms[0].0, arms[0].2);
    flatten_let(cx, tree, k, local, over, p, value, then);
}

#[allow(clippy::too_many_arguments)]
fn flatten_let(cx: &mut Cx, tree: &Tree, k: Id, local: u32, over: Id, p: Pid, value: Id, then: Id) {
    let value = expr::unadjusted(tree, value);
    // The name itself: `*x` is something else.
    // As written: `*x` may look the same in the tree.
    if !matches!(tree.exprs[value as usize].e, E::Local(l) if l == local) || star(cx, tree, k) || !written(cx, tree, over) || !written(cx, tree, then) {
        return;
    }
    let P::Adt(variant, ref fields) = tree.pats[expr::without_deref(tree, p) as usize].p else { return };
    let name = cx.name(variant);
    if !matches!(name, "Some" | "Ok") || cx.crate_of(variant) != "core" || fields.len() != 1 || !expr::irrefutable(cx, tree, fields[0].1) {
        return;
    }
    if expr::uses(cx, tree, then, local) || !cx.msrv_is(1, 29) {
        return;
    }
    let text = format!("unnecessary `if let` since only the `{name}` variant of the iterator element is used");
    cx.emit(&FLATTEN, expr::at(tree, k), text, vec![]);
}

/// Whether the value of the one `if let` in the loop is written with a `*`.
fn star(cx: &Cx, tree: &Tree, k: Id) -> bool {
    let (a, node) = expr::at(tree, k);
    let mut found = false;
    syntax::walk(cx.ast(a), node, &mut |x| {
        let n = cx.ast(a).nodes[x as usize];
        if n.kind == K::LetCond {
            found |= cx.ast(a).nodes[n.b as usize].kind == K::Deref;
        }
        true
    });
    found
}

/// `for (_, x) in v.iter().enumerate()`
fn enumerate(cx: &mut Cx, tree: &Tree, over: Id, pattern: Pid, body: Id) {
    let P::Tuple(ref parts) = tree.pats[expr::without_deref(tree, pattern) as usize].p else { return };
    if parts.len() != 2 || !unused(cx, tree, parts[0].1, body) || !matches!(cx.adt(ty(tree, over)), Some(("Enumerate", "core"))) {
        return;
    }
    // Also through the `let` that made it.
    let mut call = over;
    if let E::Local(l) = tree.exprs[call as usize].e
        && let Some((p, Some(v))) = expr::let_of(tree, l)
        && !is_mut(cx, tree, p)
    {
        call = v;
    }
    let Some(("enumerate", d, args)) = method(cx, tree, call) else { return };
    if !matches!(cx.method_of(d), Some(MethodOf::Trait("Iterator", "core"))) {
        return;
    }
    let (a, node) = expr::at(tree, call);
    if args.len() != 1 || cx.from_macro(a) || cx.from_macro(tree.pat_spans[pattern as usize].0) {
        return;
    }
    // From the dot before the name.
    let name = cx.ast(a).nodes[node as usize].tok;
    let at = (u32::MAX, cx.low.c.r.s.token_at(a, name - 1));
    if !cx.wants(&ENUMERATE, (a, node)) {
        return;
    }
    cx.emit(&ENUMERATE, at, "you seem to use `.enumerate()` and immediately discard the index", vec![]);
}
