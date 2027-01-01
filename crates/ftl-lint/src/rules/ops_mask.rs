//! A mask that decides a comparison, or does nothing to it; and a division that a method does.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::Kind;

use crate::expr::{self, ty, written};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static BAD_MASK: Lint = lint("clippy::bad_bit_mask", Group::Correctness);
static NO_MASK: Lint = lint("clippy::ineffective_bit_mask", Group::Correctness);
static SUBSEC: Lint = lint("clippy::duration_subsec", Group::Complexity);

pub static RULES: &[Rule] = &[Rule { lints: &[&BAD_MASK, &NO_MASK, &SUBSEC], pass: Pass::Body(masks) }];

fn masks(cx: &mut Cx, tree: &Tree) {
    for k in expr::walk(cx, tree).order {
        let Some((op, a, b)) = expr::binary(cx, tree, k) else { continue };
        if !written(cx, tree, k) {
            continue;
        }
        match op {
            K::Lt | K::Le | K::Gt | K::Ge | K::Eq | K::Ne => mask(cx, tree, k, op, a, b),
            K::Div => subsec(cx, tree, k, a, b),
            _ => {}
        }
    }
}

fn mirrored(op: K) -> K {
    match op {
        K::Lt => K::Gt,
        K::Le => K::Ge,
        K::Gt => K::Lt,
        K::Ge => K::Le,
        k => k,
    }
}

/// The bits of an integer that is known.
fn pattern(cx: &mut Cx, tree: &Tree, x: Id) -> Option<u128> {
    let t = cx.peel(ty(tree, x));
    let v = expr::int(cx, tree, x)? as u128;
    let n = expr::bits(cx, t)?;
    Some(if n >= 128 { v } else { v & ((1 << n) - 1) })
}

fn mask(cx: &mut Cx, tree: &Tree, k: Id, op: K, left: Id, right: Id) {
    let bit = |cx: &Cx, x: Id| expr::binary(cx, tree, x).filter(|o| matches!(o.0, K::BitAnd | K::BitOr | K::BitXor));
    let (op, (bit_op, a, b), other) = match (bit(cx, left), bit(cx, right)) {
        (Some(o), _) => (op, o, right),
        (None, Some(o)) => (mirrored(op), o, left),
        _ => return,
    };
    let integer = |cx: &Cx, x: Id| expr::is_integer(cx, cx.peel(ty(tree, x)));
    if !integer(cx, other) || !integer(cx, a) || !integer(cx, b) {
        return;
    }
    let Some(cmp) = pattern(cx, tree, other) else { return };
    let Some(mask) = pattern(cx, tree, b).or_else(|| pattern(cx, tree, a)) else { return };
    let unsigned = !expr::is_signed(cx, cx.peel(ty(tree, a)));
    // Equality, less, greater; and whether it is the opposite of that.
    let (kind, not) = match op {
        K::Eq => (K::Eq, false),
        K::Ne => (K::Eq, true),
        K::Lt => (K::Lt, false),
        K::Ge => (K::Lt, true),
        K::Gt => (K::Gt, false),
        K::Le => (K::Gt, true),
        _ => return,
    };
    let always = |value: bool| if value { "this comparison is always true" } else { "this comparison is always false" };
    let (m, c) = (format!("0x{mask:x}"), format!("0x{cmp:x}"));
    let and = bit_op == K::BitAnd;
    let or = bit_op == K::BitOr;
    let (bad, text, note) = if and && mask == 0 {
        let holds = match kind {
            K::Eq => cmp == 0,
            K::Lt => 0 < cmp,
            _ => false,
        };
        (true, always(holds != not), "`_ & 0` is always equal to zero".to_string())
    } else {
        match kind {
            K::Eq => {
                let note = if and && mask & cmp != cmp {
                    format!("`{m}` is missing bits contained in the compared constant `{c}`")
                } else if or && mask | cmp != cmp {
                    format!("`{m}` has bits not contained in the compared constant `{c}`")
                } else {
                    return;
                };
                (true, always(not), note)
            }
            K::Lt if unsigned => {
                if and && mask < cmp {
                    (true, always(!not), format!("`{m}` is less than the compared constant `{c}`"))
                } else if or && mask >= cmp {
                    (true, always(not), format!("`{m}` is greater than or equal to the compared constant `{c}`"))
                } else if bit_op == K::BitXor && mask == 0 && cmp == 0 {
                    (true, always(not), "with constants resolved this is `_ ^ 0 < 0`".to_string())
                } else if !and && u128::MAX.wrapping_shl(cmp.trailing_zeros()) & mask == 0 {
                    let note = format!("`{m}` contains only bits in the trailing zeros of the compared constant `{c}`");
                    (false, "this comparison's result is unaffected by the bitwise operation", note)
                } else {
                    return;
                }
            }
            K::Gt if unsigned => {
                if and && mask <= cmp {
                    (true, always(!not), format!("`{m}` is less than or equal to the compared constant `{c}`"))
                } else if or && mask > cmp {
                    (true, always(not), format!("`{m}` is greater than the compared constant `{c}`"))
                } else if !and && u128::MAX.unbounded_shl(cmp.trailing_ones()) & mask == 0 {
                    let note = format!("`{m}` contains only bits in the trailing ones of the compared constant `{c}`");
                    (false, "this comparison's result is unaffected by the bitwise operation", note)
                } else {
                    return;
                }
            }
            _ => return,
        }
    };
    let lint = if bad { &BAD_MASK } else { &NO_MASK };
    cx.emit(lint, expr::at(tree, k), text, vec![(NOWHERE, format!("note: {note}"))]);
}

fn subsec(cx: &mut Cx, tree: &Tree, k: Id, left: Id, right: Id) {
    let E::Call(f, ref args) = tree.exprs[left as usize].e else { return };
    if expr::node(cx, tree, left) != K::Method || args.len() != 1 {
        return;
    }
    let receiver = expr::unadjusted(tree, args[0]);
    let of = cx.peel(ty(tree, receiver));
    if !matches!(cx.kind(of), Kind::Adt(..)) || cx.adt(of) != Some(("Duration", "core")) {
        return;
    }
    let Some(d) = cx.called(tree, f) else { return };
    let instead = match (cx.name(d), expr::written_int(cx, tree, right)) {
        ("subsec_micros", Some(1_000)) | ("subsec_nanos", Some(1_000_000)) => "subsec_millis",
        ("subsec_nanos", Some(1_000)) => "subsec_micros",
        _ => return,
    };
    let help = format!("help: try: `{}.{instead}()`", expr::snippet(cx, tree, receiver));
    let text = format!("calling `{instead}()` is more concise than this calculation");
    cx.emit(&SUBSEC, expr::at(tree, k), text, vec![(NOWHERE, help)]);
}
