//! Casts of raw slices, which keep the number of elements.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::{Kind, Ty};

use crate::expr::{self, ty, written};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static RAW_PARTS: Lint = lint("clippy::cast_slice_from_raw_parts", Group::Suspicious);
static SIZES: Lint = lint("clippy::cast_slice_different_sizes", Group::Correctness);

pub static RULES: &[Rule] = &[Rule { lints: &[&RAW_PARTS, &SIZES], pass: Pass::Body(casts) }];

fn casts(cx: &mut Cx, tree: &Tree) {
    let walk = expr::walk(cx, tree);
    for &k in &walk.order {
        let E::Cast(inner) = tree.exprs[k as usize].e else { continue };
        if !written(cx, tree, k) || expr::node(cx, tree, k) != K::Cast {
            continue;
        }
        let (inner, to) = (expr::unadjusted(tree, inner), ty(tree, k));
        from_raw_parts(cx, tree, k, inner, to);
        // As clippy, which sees the blocks around the cast and not the cast as the tail of one.
        let (mut outer, mut silent) = (k, false);
        while let Some(p) = walk.parent(outer) {
            match tree.exprs[p as usize].e {
                E::Block(_, Some(end)) if end == outer => {
                    let (a, n) = expr::at(tree, p);
                    let node = cx.ast(a).nodes[n as usize];
                    silent |= node.kind == K::Block && node.a != 0 && cx.ast(a).list(node.a).len() > 1;
                }
                E::Coerce(_) => {}
                E::Cast(_) => {
                    silent = true;
                    break;
                }
                _ => break,
            }
            outer = p;
        }
        if !silent {
            slice_sizes(cx, tree, k, to, expr::at(tree, outer));
        }
    }
}

fn from_raw_parts(cx: &mut Cx, tree: &Tree, k: Id, inner: Id, to: Ty) {
    // `from_raw_parts(..) as *const [T]`
    if let Kind::Ptr(_, pointee) = cx.kind(to)
        && matches!(cx.kind(pointee), Kind::Slice(_))
        && let E::Call(f, ref args) = tree.exprs[expr::peel_blocks(tree, inner) as usize].e
        && args.len() == 2
        && let Some(d) = cx.called(tree, f)
        && cx.crate_of(d) == "core"
        && matches!(cx.name(d), "from_raw_parts" | "from_raw_parts_mut")
        && cx.def(cx.def(d).parent).kind == K::Mod
        && cx.name(cx.def(d).parent) == "raw"
        && cx.msrv_is(1, 42)
    {
        let name = cx.name(d);
        let (ptr, len) = (expr::snippet(cx, tree, args[0]), expr::snippet(cx, tree, args[1]));
        let help = format!("help: replace with: `std::ptr::slice_{name}({ptr}, {len})`");
        let to = cx.low.c.show(to);
        cx.emit(&RAW_PARTS, expr::at(tree, k), format!("casting the result of `{name}` to {to}"), vec![(NOWHERE, help)]);
    }

}

/// The size of an element of a raw slice, for those types whose layout is certain.
fn element(cx: &Cx, t: Ty) -> Option<u32> {
    let Kind::Ptr(_, s) = cx.kind(t) else { return None };
    let Kind::Slice(e) = cx.kind(s) else { return None };
    match expr::prim_name(cx, e)? {
        "bool" => Some(1),
        "char" => Some(4),
        _ => expr::bits(cx, e).map(|b| b / 8),
    }
}

/// The casts of a chain of raw slices, from the first.
fn slice_sizes(cx: &mut Cx, tree: &Tree, cast: Id, target: Ty, at: (u32, u32)) {
    let mut first = cast;
    while let E::Cast(y) = tree.exprs[first as usize].e {
        let mut y = expr::peel_blocks(tree, y);
        while let E::Block(_, Some(end)) = tree.exprs[y as usize].e {
            y = expr::peel_blocks(tree, end);
        }
        if element(cx, ty(tree, first)).is_none() || element(cx, ty(tree, y)).is_none() {
            break;
        }
        first = y;
    }
    if first == cast {
        return;
    }
    let (Some(from), Some(to)) = (element(cx, ty(tree, first)), element(cx, target)) else { return };
    if from != to && cx.msrv_is(1, 42) {
        let Kind::Ptr(_, s) = cx.kind(ty(tree, first)) else { return };
        let Kind::Ptr(_, t) = cx.kind(target) else { return };
        let (Kind::Slice(s), Kind::Slice(t)) = (cx.kind(s), cx.kind(t)) else { return };
        let (s, t) = (cx.low.c.show(s), cx.low.c.show(t));
        let text = format!("casting between raw pointers to `[{s}]` (element size {from}) and `[{t}]` (element size {to}) does not adjust the count");
        cx.emit(&SIZES, at, text, vec![]);
    }
}
