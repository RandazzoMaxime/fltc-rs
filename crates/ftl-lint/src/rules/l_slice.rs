//! `manual_option_as_slice`: `Option::as_slice` written out.

use ftl_types::tree::{E, Id, P, Pid, Tree};
use ftl_types::ty::Kind;

use crate::rules::mutil::*;
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static AS_SLICE: Lint = lint("clippy::manual_option_as_slice", Group::Complexity);

pub static RULES: &[Rule] = &[Rule { lints: &[&AS_SLICE], pass: Pass::Body(as_slice) }];

/// A function of the library of this name, named as a value.
fn function<'a>(cx: &Cx<'_, 'a>, tree: &Tree, x: Id) -> Option<u32> {
    match cx.kind(tree.exprs[x as usize].ty) {
        Kind::FnDef(d, _) if matches!(tree.exprs[x as usize].e, E::Fn) => Some(d),
        _ => None,
    }
}

fn slice_from_ref(cx: &Cx, d: u32) -> bool {
    std_name(cx, d) == "from_ref" && cx.name(cx.parent(d)) != "array"
}

fn unreferenced(tree: &Tree, x: Id) -> Id {
    let mut x = peel_block(tree, x);
    while let E::Ref(_, y) | E::Deref(y) | E::OverDeref(y) | E::Coerce(y) = tree.exprs[x as usize].e {
        x = peel_block(tree, y);
    }
    x
}

/// `&[]`, `&[][..]`, `&[..][..0]` or `Default::default()`.
fn empty(cx: &mut Cx, tree: &Tree, x: Id) -> bool {
    let x = unreferenced(tree, x);
    match tree.exprs[x as usize].e {
        E::Array(ref l) => l.is_empty(),
        E::Index(of, range) | E::OverIndex(of, range) => {
            let E::Array(ref l) = tree.exprs[unreferenced(tree, of) as usize].e else { return false };
            if l.is_empty() {
                return true;
            }
            // `..0`.
            matches!(tree.exprs[range as usize].e, E::Adt(d, ref fields, _)
                if cx.name(d) == "RangeTo" && matches!(fields[..], [(_, end)] if lit_int(tree, end) == Some(0)))
        }
        E::Call(f, ref args) => args.is_empty() && cx.called(tree, f).is_some_and(|d| std_name(cx, d) == "default"),
        _ => false,
    }
}

fn returns_empty(cx: &mut Cx, tree: &Tree, x: Id) -> bool {
    if function(cx, tree, x).is_some_and(|d| std_name(cx, d) == "default") {
        return true;
    }
    closure(cx, tree, x).is_some_and(|(_, body)| empty(cx, tree, body))
}

/// The variant of `Option` that a pattern is, and the local that it binds.
fn option_pattern(cx: &Cx, tree: &Tree, p: Pid) -> Option<Option<u32>> {
    let p = crate::expr::without_deref(tree, p);
    let P::Adt(v, ref fields) = tree.pats[p as usize].p else { return None };
    match (std_name(cx, v), &fields[..]) {
        ("None", []) => Some(None),
        ("Some", &[(_, q)]) => match tree.pats[q as usize].p {
            P::Bind(l, _, None) => Some(Some(l)),
            _ => None,
        },
        _ => None,
    }
}

/// `std::slice::from_ref(local)`.
fn wraps(cx: &Cx, tree: &Tree, x: Id, local: u32) -> bool {
    path_call(cx, tree, peel_block(tree, x))
        .is_some_and(|(d, args)| slice_from_ref(cx, d) && matches!(args, &[a] if matches!(tree.exprs[a as usize].e, E::Local(l) if l == local)))
}

fn as_ref(cx: &mut Cx, tree: &Tree, x: Id, whole: Id) {
    let Some(m) = mcall(cx, tree, strip(tree, x)) else { return };
    let since = if crate::expr::in_const(cx) { 84 } else { 75 };
    if !m.is("Option", "as_ref") || !cx.msrv_is(1, since) {
        return;
    }
    let help = format!("help: use `Option::as_slice` directly: `{}.as_slice()`", text(cx, tree, m.recv));
    cx.emit(&AS_SLICE, tree.spans[whole as usize], "manual implementation of `Option::as_slice`", vec![(NOWHERE, help)]);
}

fn as_slice(cx: &mut Cx, tree: &Tree) {
    for k in 0..tree.exprs.len() as Id {
        if cx.macro_written(tree.spans[k as usize]) {
            continue;
        }
        match tree.exprs[k as usize].e {
            E::Match(scrutinee, ref arms) => {
                let [a, b] = arms[..] else { continue };
                for (some, none) in [(a, b), (b, a)] {
                    if some.1.is_none()
                        && none.1.is_none()
                        && let Some(Some(l)) = option_pattern(cx, tree, some.0)
                        && option_pattern(cx, tree, none.0) == Some(None)
                        && empty(cx, tree, none.2)
                        && wraps(cx, tree, some.2, l)
                    {
                        as_ref(cx, tree, scrutinee, k);
                        break;
                    }
                }
            }
            E::If(cond, then, Some(other)) => {
                if let E::Let(p, init) = tree.exprs[cond as usize].e
                    && let Some(Some(l)) = option_pattern(cx, tree, p)
                    && wraps(cx, tree, then, l)
                    && empty(cx, tree, other)
                {
                    as_ref(cx, tree, init, k);
                }
            }
            E::Call(..) => {
                let Some(m) = mcall(cx, tree, k) else { continue };
                if !m.is_of(&["Option"]) {
                    continue;
                }
                let from_ref = |cx: &Cx, x: Id| function(cx, tree, strip(tree, x)).is_some_and(|d| slice_from_ref(cx, d));
                let mapped = match (m.name, &m.args[..]) {
                    ("unwrap_or_default", []) => true,
                    ("unwrap_or", &[or]) => empty(cx, tree, or),
                    ("unwrap_or_else", &[or]) => returns_empty(cx, tree, or),
                    ("map_or", &[or, f]) if empty(cx, tree, or) && from_ref(cx, f) => {
                        as_ref(cx, tree, m.recv, k);
                        false
                    }
                    ("map_or_else", &[or, f]) if returns_empty(cx, tree, or) && from_ref(cx, f) => {
                        as_ref(cx, tree, m.recv, k);
                        false
                    }
                    _ => false,
                };
                if mapped
                    && let Some(map) = inner(cx, tree, &m)
                    && map.is("Option", "map")
                    && from_ref(cx, map.args[0])
                {
                    as_ref(cx, tree, map.recv, k);
                }
            }
            _ => {}
        }
    }
}
