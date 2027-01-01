//! Calls of methods of the library that there is a better one for.

use ftl_expand::BY_TOKEN;
use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, P, Tree};
use ftl_types::ty::Kind;

use crate::{Cx, Group, Lint, MethodOf, Pass, Rule, lint};

static AS_CHUNKS: Lint = lint("clippy::chunks_exact_to_as_chunks", Group::Style);
static MAP_OR: Lint = lint("clippy::unnecessary_map_or", Group::Style);
static LAZY: Lint = lint("clippy::unnecessary_lazy_evaluations", Group::Style);

pub static RULES: &[Rule] = &[Rule { lints: &[&AS_CHUNKS, &MAP_OR, &LAZY], pass: Pass::Body(methods) }];

fn methods(cx: &mut Cx, tree: &Tree) {
    for (k, x) in tree.exprs.iter().enumerate() {
        let E::Call(f, ref args) = x.e else { continue };
        let at = tree.spans[k];
        if cx.from_macro(at.0) || args.is_empty() || cx.ast(at.0).nodes[at.1 as usize].kind != K::Method {
            continue;
        }
        let Some(d) = cx.called(tree, f) else { continue };
        if !matches!(cx.crate_of(d), "core" | "alloc" | "std") {
            continue;
        }
        let Some(MethodOf::Type(this)) = cx.method_of(d) else { continue };
        let name = cx.name(d);
        let of = match cx.kind(this) {
            Kind::Slice(_) => "slice",
            Kind::Prim(0) => "bool",
            _ => cx.adt(this).map_or("", |a| a.0),
        };
        match (of, name) {
            ("slice", "chunks_exact" | "chunks_exact_mut") if args.len() == 2 => as_chunks(cx, tree, at, name, args[1]),
            ("Option" | "Result", "map_or") if args.len() == 3 => map_or(cx, tree, at, of, args[1], args[2]),
            ("Option" | "Result" | "bool", _) if args.len() >= 2 => lazy(cx, tree, at, (of, name), args[0], args[1]),
            _ => {}
        }
    }
}

/// Whether the value is known when the program is built.
fn is_const(tree: &Tree, x: Id) -> bool {
    match tree.exprs[x as usize].e {
        E::Int(_) | E::Const(..) | E::Param(_) | E::Ahead(_) => true,
        E::Bin(_, a, b) => is_const(tree, a) && is_const(tree, b),
        E::Cast(a) => is_const(tree, a),
        _ => false,
    }
}

fn as_chunks(cx: &mut Cx, tree: &Tree, at: (u32, u32), name: &str, size: Id) {
    if !is_const(tree, size) || !cx.msrv_is(1, 88) {
        return;
    }
    cx.emit(&AS_CHUNKS, (at.0, at.1 | BY_TOKEN), format!("using `{name}` with a constant chunk size"), vec![]);
}

fn boolean(tree: &Tree, x: Id) -> Option<bool> {
    // `true` and `false` are numbers of their type.
    match tree.exprs[x as usize].e {
        E::Int(n) if tree.exprs[x as usize].ty == ftl_types::ty::BOOL => Some(n.get() != 0),
        _ => None,
    }
}

fn map_or(cx: &mut Cx, tree: &Tree, at: (u32, u32), of: &str, default: Id, map: Id) {
    let Some(value) = boolean(tree, default) else { return };
    let closure = matches!(tree.exprs[map as usize].e, E::Closure(_));
    let newer = if value { of == "Option" && cx.msrv_is(1, 82) } else { cx.msrv_is(1, 70) };
    // `Result::map_or(false, |_| true)` asks which of the two it is.
    let query = of == "Result"
        && match tree.exprs[map as usize].e {
            E::Closure(n) => boolean(tree, cx.low.c.closures[n as usize].body).is_some_and(|b| b != value),
            _ => false,
        };
    // `map_or(false, |x| x == y)` is a comparison of the whole value, whatever the version.
    let compares = closure
        && matches!(tree.exprs[map as usize].e, E::Closure(n) if matches!(tree.exprs[cx.low.c.closures[n as usize].body as usize].e, E::Bin(K::Eq, ..) if !value)
            || matches!(tree.exprs[cx.low.c.closures[n as usize].body as usize].e, E::Bin(K::Ne, ..) if value));
    if newer || query || compares {
        cx.emit(&MAP_OR, at, "this `map_or` can be simplified", vec![]);
    }
}

fn lazy(cx: &mut Cx, tree: &Tree, at: (u32, u32), (of, name): (&str, &str), recv: Id, arg: Id) {
    let (instead, takes) = match (of, name) {
        ("bool", "then") => ("then_some", 0),
        ("Option", "unwrap_or_else") => ("unwrap_or", 0),
        ("Result", "unwrap_or_else") => ("unwrap_or", 1),
        ("Option", "get_or_insert_with") => ("get_or_insert", 0),
        ("Option", "map_or_else") => ("map_or", 0),
        ("Result", "map_or_else") => ("map_or", 1),
        ("Option", "ok_or_else") => ("ok_or", 0),
        ("Option", "or_else") => ("or", 0),
        ("Result", "or_else") => ("or", 1),
        ("Option", "and_then") => ("and", 1),
        ("Result", "and_then") => ("and", 1),
        _ => return,
    };
    let E::Closure(n) = tree.exprs[arg as usize].e else { return };
    // clippy does not see through a receiver that a macro wrote, as `matches!(..).then(..)`.
    if cx.from_macro(tree.spans[crate::expr::unadjusted(tree, recv) as usize].0) {
        return;
    }
    let closure = &cx.low.c.closures[n as usize];
    let (body, pats) = (closure.body, closure.pats.clone());
    if pats.len() != takes {
        return;
    }
    // The parameter may not be used.
    for p in pats {
        match tree.pats[p as usize].p {
            P::Wild => {}
            P::Tuple(ref l) if l.is_empty() => {}
            P::Bind(local, _, None) if !uses(tree, body, local) => {}
            _ => return,
        }
    }
    // As clippy: what a macro wrote is left alone.
    if cx.from_macro(tree.spans[body as usize].0) || !cheap(cx, tree, body) {
        return;
    }
    let msg = match of {
        "Option" => "unnecessary closure used to substitute value for `Option::None`",
        "Result" => "unnecessary closure used to substitute value for `Result::Err`",
        _ => "unnecessary closure used with `bool::then`",
    };
    let help = format!("help: use `{instead}` instead");
    cx.emit(&LAZY, at, msg, vec![(crate::NOWHERE, help)]);
}

/// Whether the local is read in the body; only what `cheap` looks into is searched.
fn uses(tree: &Tree, x: Id, local: u32) -> bool {
    let mut found = false;
    each(tree, x, &mut |e| {
        found |= matches!(e, E::Local(l) if *l == local);
    });
    found
}

fn each(tree: &Tree, x: Id, f: &mut dyn FnMut(&E)) {
    let e = &tree.exprs[x as usize].e;
    f(e);
    let mut go = |y: Id| each(tree, y, f);
    match e {
        E::Field(y, _) | E::Deref(y) | E::Ref(_, y) | E::Neg(y) | E::Not(y) | E::Cast(y) | E::Coerce(y) | E::Repeat(y) | E::OverDeref(y) => go(*y),
        E::Bin(_, a, b) | E::And(a, b) | E::Or(a, b) | E::Index(a, b) => {
            go(*a);
            go(*b);
        }
        E::Tuple(l) | E::Array(l) => l.iter().for_each(|&y| go(y)),
        E::Call(_, l) => l.iter().for_each(|&y| go(y)),
        E::Adt(_, l, base) => {
            l.iter().for_each(|y| go(y.1));
            base.iter().for_each(|&y| go(y));
        }
        E::Block(_, Some(y)) => go(*y),
        _ => {}
    }
}

/// What may as well be computed when it is not needed: cheap, and cannot panic or destroy something.
pub(super) fn cheap(cx: &mut Cx, tree: &Tree, x: Id) -> bool {
    let number = |cx: &Cx, y: Id| {
        let t = tree.exprs[y as usize].ty;
        matches!(cx.kind(t), Kind::Prim(_))
    };
    let float = |cx: &Cx, y: Id| matches!(cx.kind(tree.exprs[y as usize].ty), Kind::Prim(p) if ftl_resolve::PRIMITIVES[p as usize].starts_with('f'));
    match &tree.exprs[x as usize].e {
        E::Int(_) | E::Float(_) | E::Str(_) | E::Bytes(_) | E::Local(_) | E::Const(..) | E::Param(_) | E::Static(_) | E::Fn => true,
        E::Field(y, _) | E::Ref(_, y) | E::Coerce(y) | E::Cast(y) | E::Repeat(y) => cheap(cx, tree, *y),
        E::Deref(y) => matches!(cx.kind(tree.exprs[*y as usize].ty), Kind::Ref(..)) && cheap(cx, tree, *y),
        E::Neg(y) => float(cx, *y) && cheap(cx, tree, *y),
        E::Not(y) => number(cx, *y) && cheap(cx, tree, *y),
        E::And(a, b) | E::Or(a, b) => cheap(cx, tree, *a) && cheap(cx, tree, *b),
        E::Bin(op, a, b) => {
            // Integers may overflow or divide by zero.
            let safe = matches!(op, K::Eq | K::Ne | K::Lt | K::Gt | K::Le | K::Ge | K::BitAnd | K::BitOr | K::BitXor) || float(cx, *a);
            safe && number(cx, *a) && number(cx, *b) && cheap(cx, tree, *a) && cheap(cx, tree, *b)
        }
        E::Tuple(l) | E::Array(l) => l.iter().all(|&y| cheap(cx, tree, y)),
        E::Adt(_, l, None) => !crate::expr::has_drop(cx, tree.exprs[x as usize].ty, 0) && l.iter().all(|y| cheap(cx, tree, y.1)),
        E::Block(stmts, Some(y)) => stmts.is_empty() && cheap(cx, tree, *y),
        E::Call(f, args) => {
            let Some(d) = cx.called(tree, *f) else { return false };
            let name = cx.name(d);
            let constructor = matches!(cx.def(d).kind, K::Struct | K::Variant);
            let accessor = args.len() == 1
                && (matches!(name, "len" | "is_empty") || name.starts_with("as_"))
                && matches!(cx.crate_of(d), "core" | "alloc" | "std")
                && matches!(cx.method_of(d), Some(MethodOf::Type(_)));
            // What owns something would be destroyed where it was not before.
            let owns = constructor && args.iter().any(|&y| matches!(tree.exprs[y as usize].e, E::Local(_)) && cx.adt(tree.exprs[y as usize].ty).is_some());
            let dropped = constructor && crate::expr::has_drop(cx, tree.exprs[x as usize].ty, 0);
            !owns && !dropped && (constructor || accessor) && args.iter().all(|&y| cheap(cx, tree, y))
        }
        _ => false,
    }
}
