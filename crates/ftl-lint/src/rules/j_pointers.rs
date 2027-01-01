//! `size_of_ref`, `size_of_in_element_count` and `ptr_eq`.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::{Kind, Ty};

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, expr, lint};

static SIZE_OF_REF: Lint = lint("clippy::size_of_ref", Group::Suspicious);
static ELEMENT_COUNT: Lint = lint("clippy::size_of_in_element_count", Group::Correctness);
static PTR_EQ: Lint = lint("clippy::ptr_eq", Group::Style);

pub static RULES: &[Rule] = &[Rule { lints: &[&SIZE_OF_REF, &ELEMENT_COUNT, &PTR_EQ], pass: Pass::Body(pointers) }];

/// The function of the standard library that `x` calls, with its arguments and what it is used for.
fn std_fn<'a>(cx: &Cx<'_, 'a>, tree: &Tree, x: Id) -> Option<(&'a str, Vec<Id>, Vec<Ty>)> {
    let E::Call(f, ref args) = tree.exprs[x as usize].e else { return None };
    let Kind::FnDef(d, used) = cx.kind(tree.exprs[f as usize].ty) else { return None };
    matches!(cx.crate_of(d), "core" | "alloc" | "std").then(|| (cx.name(d), args.to_vec(), cx.low.c.t.get(used).to_vec()))
}

/// The type whose size a count is made of, as in `n * size_of::<T>()`.
fn size_of_ty(cx: &Cx, tree: &Tree, x: Id, inverted: bool) -> Option<Ty> {
    match tree.exprs[x as usize].e {
        E::Call(..) if !inverted => match std_fn(cx, tree, x)? {
            ("size_of" | "size_of_val", _, used) => used.first().copied(),
            _ => None,
        },
        E::Bin(K::Mul, a, b) => size_of_ty(cx, tree, a, inverted).or_else(|| size_of_ty(cx, tree, b, inverted)),
        E::Bin(K::Div, a, b) => size_of_ty(cx, tree, a, inverted).or_else(|| size_of_ty(cx, tree, b, !inverted)),
        E::Cast(a) => size_of_ty(cx, tree, a, inverted),
        _ => None,
    }
}

fn pointers(cx: &mut Cx, tree: &Tree) {
    const FUNCTIONS: [&str; 7] = ["copy", "copy_nonoverlapping", "slice_from_raw_parts", "slice_from_raw_parts_mut", "swap_nonoverlapping", "from_raw_parts", "from_raw_parts_mut"];
    const METHODS: [&str; 10] = ["copy_to", "copy_from", "copy_to_nonoverlapping", "copy_from_nonoverlapping", "add", "wrapping_add", "sub", "wrapping_sub", "offset", "wrapping_offset"];
    for (k, x) in tree.exprs.iter().enumerate() {
        let k = k as Id;
        let at = tree.spans[k as usize];
        if cx.from_macro(at.0) {
            continue;
        }
        if let E::Bin(op @ (K::Eq | K::Ne), a, b) = x.e {
            ptr_eq(cx, tree, k, op == K::Eq, a, b);
            continue;
        }
        let Some((name, args, used)) = std_fn(cx, tree, k) else { continue };
        if name == "size_of_val" && args.len() == 1 {
            if let Kind::Ref(_, t) = cx.kind(tree.exprs[args[0] as usize].ty)
                && matches!(cx.kind(t), Kind::Ref(..))
            {
                let notes = vec![(NOWHERE, "help: dereference the argument to `size_of_val()` to get the size of the value instead of the size of the reference-type".into())];
                cx.emit(&SIZE_OF_REF, at, "argument to `size_of_val()` is a reference to a reference", notes);
            }
            continue;
        }
        let method = expr::node(cx, tree, k) == K::Method;
        let pointee = if method && METHODS.contains(&name) && args.len() >= 2 {
            let mut first = args[0];
            while let E::Coerce(y) = tree.exprs[first as usize].e {
                first = y;
            }
            match cx.kind(tree.exprs[first as usize].ty) {
                Kind::Ptr(_, t) => Some(t),
                _ => None,
            }
        } else if !method && FUNCTIONS.contains(&name) && args.len() >= 2 {
            used.first().copied()
        } else {
            None
        };
        let Some(pointee) = pointee else { continue };
        let count = args[args.len() - 1];
        if expr::prim_name(cx, pointee) != Some("u8") && size_of_ty(cx, tree, count, false) == Some(pointee) {
            let text = "found a count of bytes instead of a count of elements of `T`";
            let help = "help: use a count of elements instead of a count of bytes, it already gets multiplied by the size of the type";
            cx.emit(&ELEMENT_COUNT, tree.spans[count as usize], text, vec![(NOWHERE, help.into())]);
        }
    }
}

/// `a as usize == b as usize` and `a as *const _ == b as *const _` on raw pointers.
fn ptr_eq(cx: &mut Cx, tree: &Tree, k: Id, equal: bool, a: Id, b: Id) {
    let at = tree.spans[k as usize];
    let ty = |x: Id| tree.exprs[x as usize].ty;
    let cast = |x: Id| match tree.exprs[x as usize].e {
        E::Cast(y) | E::Coerce(y) if !cx.from_macro(tree.spans[x as usize].0) => Some(y),
        _ => None,
    };
    let (mut a, mut b, mut peeled) = match (tree.exprs[a as usize].e.clone(), tree.exprs[b as usize].e.clone()) {
        (E::Cast(x), E::Cast(y)) if expr::prim_name(cx, ty(a)) == Some("usize") && expr::prim_name(cx, ty(b)) == Some("usize") => (x, y, true),
        _ => (a, b, false),
    };
    if !matches!(cx.kind(ty(a)), Kind::Ptr(..)) || !matches!(cx.kind(ty(b)), Kind::Ptr(..)) {
        return;
    }
    for x in [&mut a, &mut b] {
        while let Some(y) = cast(*x)
            && expr::node(cx, tree, *x) == K::Cast
            && let Kind::Ptr(_, to) = cx.kind(ty(*x))
            && let Kind::Ptr(_, from) | Kind::Ref(_, from) = cx.kind(ty(y))
            && to == from
        {
            (*x, peeled) = (y, true);
        }
    }
    if !peeled {
        return;
    }
    let (one, two) = (expr::snippet(cx, tree, a), expr::snippet(cx, tree, b));
    let not = if equal { "" } else { "!" };
    let notes = vec![(NOWHERE, format!("help: try: `{not}std::ptr::eq({one}, {two})`"))];
    cx.emit(&PTR_EQ, at, "use `std::ptr::eq` when comparing raw pointers", notes);
}
