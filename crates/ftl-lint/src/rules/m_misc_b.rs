//! More of `m_misc`.


use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::Kind;

use crate::rules::mutil::*;
use crate::{Cx, MethodOf, parents};
use crate::rules::m_misc::*;

pub(super) fn extend_drain<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let Some(d) = mcall(cx, tree, m.args[0]) else { return };
    if d.name != "drain" || !d.std {
        return;
    }
    let to = cx.peel(ty(tree, m.recv));
    let from = cx.peel(ty(tree, d.recv));
    let of = std_adt(cx, to);
    if !matches!(of, "Vec" | "VecDeque" | "BinaryHeap") || std_adt(cx, from) != of {
        return;
    }
    let full = match d.args[..] {
        [] => of == "BinaryHeap",
        [r] => of != "BinaryHeap" && matches!(tree.exprs[r as usize].e, E::Adt(x, ..) if std_name(cx, x) == "RangeFull"),
        _ => false,
    };
    if full {
        let msg = format!("use of `extend` instead of `append` for moving the full contents of a second `{of}`");
        cx.emit(&EXTEND_DRAIN, m.at, msg, vec![]);
    }
}

pub(super) fn drain_collect<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let Some(d) = inner(cx, tree, m) else { return };
    if d.name != "drain" || !d.std {
        return;
    }
    let t = cx.peel(ty(tree, d.recv));
    if ty(tree, m.k) != t || !matches!(std_adt(cx, t), "String" | "HashMap" | "HashSet" | "BinaryHeap" | "Vec" | "VecDeque") {
        return;
    }
    if drains_all(cx, tree, d.recv, &d.args) {
        let msg = "draining all elements of a collection into a new collection of the same type";
        cx.emit(&DRAIN_COLLECT, m.at, msg, vec![(crate::NOWHERE, "help: use `mem::take` to avoid creating a new allocation".into())]);
    }
}

/// `v.iter().zip(0..v.len())`, which is `v.iter().enumerate()`.
pub(super) fn zip_range<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let Some(iter) = inner(cx, tree, m) else { return };
    if iter.name != "iter" || !iter.args.is_empty() {
        return;
    }
    let E::Adt(d, ref fields, None) = tree.exprs[m.args[0] as usize].e else { return };
    let &[(_, a), (_, b)] = &fields[..] else { return };
    if std_name(cx, d) != "Range" || lit_int(tree, a) != Some(0) {
        return;
    }
    if let Some(len) = mcall(cx, tree, b)
        && len.name == "len"
        && len.args.is_empty()
        && same(cx, tree, len.recv, iter.recv)
    {
        cx.emit(&ZIP_RANGE, m.at, "using `.zip()` with a range and `.len()`", vec![]);
    }
}

/// The value of an integer that is known: written, negated, `MAX`, `MIN` or a constant.
pub(super) fn value(cx: &Cx, tree: &Tree, x: Id, min: i128, max: i128) -> Option<i128> {
    if let E::Neg(y) = tree.exprs[x as usize].e {
        return value(cx, tree, y, min, max).map(|v| -v);
    }
    if let E::Const(d, _) = tree.exprs[x as usize].e
        && !std_name(cx, d).is_empty()
    {
        return match cx.name(d) {
            "MAX" => Some(max),
            "MIN" => Some(min),
            _ => None,
        };
    }
    if let E::Bin(ftl_syntax::Kind::Sub | ftl_syntax::Kind::Add, y, z) = tree.exprs[x as usize].e
        && lit_int(tree, z) == Some(0)
    {
        return value(cx, tree, y, min, max);
    }
    lit_int(tree, x).and_then(|v| i128::try_from(v).ok())
}

/// `x.max(0)` of an unsigned number, `x.min(u8::MAX)` and such.
pub(super) fn min_max<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let t = ty(tree, m.recv);
    let Kind::Prim(p) = cx.kind(t) else { return };
    let (min, max) = match ftl_resolve::PRIMITIVES[p as usize] {
        "u8" => (0, u8::MAX as i128),
        "u16" => (0, u16::MAX as i128),
        "u32" => (0, u32::MAX as i128),
        "u64" => (0, u64::MAX as i128),
        "i8" => (i8::MIN as i128, i8::MAX as i128),
        "i16" => (i16::MIN as i128, i16::MAX as i128),
        "i32" => (i32::MIN as i128, i32::MAX as i128),
        "i64" => (i64::MIN as i128, i64::MAX as i128),
        // Their size is of the target.
        "usize" => (0, i128::MAX),
        _ => return,
    };
    let arg = m.args[0];
    let least = m.name == "min";
    let (a, b) = (value(cx, tree, m.recv, min, max), value(cx, tree, arg, min, max));
    // How the two compare: known for both, or since one is at an end of the range.
    let order = match (a, b) {
        (Some(a), Some(b)) => a.cmp(&b),
        (Some(a), _) if a == min => std::cmp::Ordering::Less,
        (Some(a), _) if a == max => std::cmp::Ordering::Greater,
        (_, Some(b)) if b == min => std::cmp::Ordering::Greater,
        (_, Some(b)) if b == max => std::cmp::Ordering::Less,
        _ => return,
    };
    let result = if least && order.is_ge() || !least && order.is_le() { arg } else { m.recv };
    let (x, y) = (text(cx, tree, m.recv), text(cx, tree, arg));
    let msg = format!("`{x}` is never {} than `{y}` and has therefore no effect", if order.is_ge() { "smaller" } else { "greater" });
    let help = format!("help: try `{}`", text(cx, tree, result));
    cx.emit(&MIN_MAX, m.at, msg, vec![(crate::NOWHERE, help)]);
}

/// `v.as_slice().len()`, which `Vec` has too.
pub(super) fn as_slice<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>, up: &mut Option<Vec<Id>>) {
    if std_adt(cx, cx.peel(ty(tree, m.recv))) != "Vec" {
        return;
    }
    let up = up.get_or_insert_with(|| parents(tree));
    let mut p = up[m.k as usize];
    while p != Id::MAX && tree.spans[p as usize] == tree.spans[m.k as usize] {
        p = up[p as usize];
    }
    let Some(parent) = (p != Id::MAX).then(|| mcall(cx, tree, p)).flatten() else { return };
    // Only a method that is found on `Vec` too: one of a slice, not of a trait.
    let inherent = matches!(cx.method_of(parent.d), Some(MethodOf::Type(_)));
    if strip(tree, parent.recv_raw) != m.k || matches!(parent.name, "as_ptr" | "as_mut_ptr") || !inherent {
        return;
    }
    let msg = format!("this `{}` is unnecessary because the following method (`{}`) can be called on `Vec` directly", m.name, parent.name);
    cx.emit(&AS_SLICE, after_receiver(cx, m.name_at), msg, vec![(crate::NOWHERE, format!("help: remove `{}`", m.name))]);
}

pub static RULES: &[crate::Rule] = &[];
