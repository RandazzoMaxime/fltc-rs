//! More of `m_extra`.


use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, P, Tree};
use ftl_types::ty::Kind;

use crate::rules::mutil::*;
use crate::Cx;
use crate::rules::m_extra::*;

/// `filter(Option::is_some)` which is not followed by `map`.
pub(super) fn filter_variant(cx: &mut Cx, tree: &Tree, m: &Mcall) {
    let f = strip(tree, m.args[0]);
    // What a comment explains stays.
    let (a, node) = tree.spans[m.args[0] as usize];
    let written = crate::syntax::snippet(cx.low.c.r.s, a, node);
    if written.contains("//") || written.contains("/*") {
        return;
    }
    let name = match tree.exprs[f as usize].e {
        E::Fn => match cx.kind(ty(tree, f)) {
            Kind::FnDef(d, _) => Some(std_name(cx, d)),
            _ => None,
        },
        _ => {
            let Some((pats, body)) = closure(cx, tree, f) else { return };
            let [p] = pats[..] else { return };
            let under = match tree.pats[p as usize].p {
                P::Deref(q) => q,
                _ => p,
            };
            let Some(l) = pat_local(tree, under) else { return };
            let body = peel_block(tree, body);
            let is = |x: Id| matches!(tree.exprs[strip(tree, x) as usize].e, E::Local(n) if n == l);
            if let Some(c) = mcall_any(cx, tree, body) {
                (is(c.recv) && c.std && c.args.is_empty()).then_some(c.name)
            } else {
                match path_call(cx, tree, body) {
                    Some((d, &[a])) if is(a) => Some(std_name(cx, d)),
                    _ => None,
                }
            }
        }
    };
    let (lint, variant, method) = match name {
        Some("is_some") => (&IS_SOME, "Option", "is_some"),
        Some("is_ok") => (&IS_OK, "Result", "is_ok"),
        _ => return,
    };
    // `filter(..).map(..)` is for another rule.
    let followed = tree.exprs.iter().enumerate().any(|(n, x)| match x.e {
        E::Call(_, ref args) if args.first().is_some_and(|&a| strip(tree, a) == m.k) => {
            mcall_any(cx, tree, n as Id).is_some_and(|c| c.name == "map")
        }
        _ => false,
    });
    if !followed {
        cx.emit(lint, m.name_at, format!("`filter` for `{method}` on iterator over `{variant}`"), help("consider using `flatten` instead"));
    }
}

pub(super) fn newline<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let Some(trim) = inner(cx, tree, m) else { return };
    if trim.name != "trim" || trim.of != "str" {
        return;
    }
    let a = m.args[0];
    let (tree_of, node) = tree.spans[a as usize];
    let written = crate::syntax::snippet(cx.low.c.r.s, tree_of, node);
    let is = lit_str(tree, a).is_some_and(|s| s == b"\n" || s == b"\r\n") || written == "'\\n'";
    if is && !matches!(tree.exprs[trim.recv as usize].e, E::Const(..) | E::Str(_)) {
        cx.emit(&NEWLINE, m.at, "using `str.trim().split()` with hard-coded newlines", help("use `str.lines()` instead"));
    }
}

/// `x.map(f) == Some(true)`, and `x.is_none() || x.is_some_and(f)`.
pub(super) fn compared(cx: &mut Cx, tree: &Tree, k: Id) {
    let at = tree.spans[k as usize];
    let (a, b) = match tree.exprs[k as usize].e {
        E::Bin(K::Eq | K::Ne, a, b) => (a, b),
        E::Call(_, ref args) if args.len() == 2 && matches!(node_kind(cx, at), K::Eq | K::Ne) => (args[0], args[1]),
        // Without the reference that `PartialEq` takes.
        E::Or(a, b) => return none_or(cx, tree, k, a, b),
        _ => return,
    };
    if macro_written(cx, at) || !msrv(cx, 1, 70) {
        return;
    }
    let bare = |mut x: Id| {
        while let E::Ref(_, y) = tree.exprs[x as usize].e {
            x = y;
        }
        x
    };
    for (one, other) in [(bare(a), bare(b)), (bare(b), bare(a))] {
        let Some((variant @ ("Some" | "Ok"), args)) = ctor(cx, tree, one) else { continue };
        if args.first().and_then(|&v| lit_bool(tree, v)).is_none() {
            continue;
        }
        let Some(map) = mcall(cx, tree, other) else { continue };
        if map.name == "map" && map.std && matches!(map.of, "Option" | "Result") {
            let op = if node_kind(cx, at) == K::Eq { "==" } else { "!=" };
            // `!=` is said with `is_none_or`.
            if op == "!=" && map.of == "Option" && !msrv(cx, 1, 82) {
                return;
            }
            cx.emit(&VARIANT_AND, at, format!("called `.map() {op} {variant}()`"), help("use"));
            return;
        }
    }
}

pub(super) fn none_or(cx: &mut Cx, tree: &Tree, k: Id, a: Id, b: Id) {
    let (Some(x), Some(y)) = (mcall(cx, tree, a), mcall(cx, tree, b)) else { return };
    let (none, some) = if x.name == "is_none" { (x, y) } else { (y, x) };
    if none.name != "is_none" || some.name != "is_some_and" || none.of != "Option" || some.of != "Option" || !none.std || !some.std {
        return;
    }
    let plain = matches!(tree.exprs[none.recv as usize].e, E::Local(_) | E::Field(..));
    if plain && same(cx, tree, none.recv, some.recv) && msrv(cx, 1, 82) {
        cx.emit(&VARIANT_AND, tree.spans[k as usize], "manual implementation of `Option::is_none_or`", help("use"));
    }
}

/// `map(f).unwrap_or_default()` that gives a `bool`.
pub(super) fn variant_and<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let Some(map) = inner(cx, tree, m) else { return };
    if map.name != "map" || map.of != m.of || !map.std || ty(tree, m.k) != ftl_types::ty::BOOL || !msrv(cx, 1, 70) {
        return;
    }
    let value = if m.of == "Option" { "an `Option`" } else { "a `Result`" };
    let method = if m.of == "Option" { "is_some_and" } else { "is_ok_and" };
    cx.emit(&VARIANT_AND, map.name_at, format!("called `map(<f>).unwrap_or_default()` on {value} value"), help(&format!("use `{method}` instead")));
}

/// `v.iter().filter(|&&b| b == x).count()` of bytes.
pub(super) fn bytecount<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let Some(filter) = inner(cx, tree, m) else { return };
    if filter.name != "filter" || filter.of != "Iterator" || filter.args.len() != 1 {
        return;
    }
    // Over the elements of a slice, not the bytes that a text gives.
    let over_slice = mcall_any(cx, tree, filter.recv).is_some_and(|c| c.of == "slice" && matches!(c.name, "iter" | "iter_mut"));
    if !over_slice {
        return;
    }
    let Some((pats, body)) = closure(cx, tree, filter.args[0]) else { return };
    let [mut p] = pats[..] else { return };
    while let P::Deref(q) = tree.pats[p as usize].p {
        p = q;
    }
    let Some(l) = pat_local(tree, p) else { return };
    let body = peel_block(tree, body);
    let (a, b) = match tree.exprs[body as usize].e {
        E::Bin(K::Eq, a, b) => (a, b),
        E::Call(_, ref args) if args.len() == 2 && node_kind(cx, tree.spans[body as usize]) == K::Eq => (args[0], args[1]),
        _ => return,
    };
    let is = |mut x: Id| {
        while let E::Deref(y) | E::Ref(_, y) = tree.exprs[x as usize].e {
            x = y;
        }
        matches!(tree.exprs[x as usize].e, E::Local(n) if n == l)
    };
    let needle = match (is(a), is(b)) {
        (true, false) => b,
        (false, true) => a,
        _ => return,
    };
    if peeled(cx, ty(tree, needle)) == "u8" && !uses_local(cx, tree, needle, l) {
        cx.emit(&BYTECOUNT, m.at, "you appear to be counting bytes the naive way", help("consider using the bytecount crate"));
    }
}

pub static RULES: &[crate::Rule] = &[];
