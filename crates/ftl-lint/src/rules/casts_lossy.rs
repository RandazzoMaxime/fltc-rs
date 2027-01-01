//! Casts between numbers that may change the value, or that `From` could say.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::{Kind, Ty};

use crate::expr::{self, Value, ty, written};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint, syntax};

static LOSSLESS: Lint = lint("clippy::cast_lossless", Group::Pedantic);
static PRECISION: Lint = lint("clippy::cast_precision_loss", Group::Pedantic);
static WRAP: Lint = lint("clippy::cast_possible_wrap", Group::Pedantic);
static TRUNCATION: Lint = lint("clippy::cast_possible_truncation", Group::Pedantic);
static SIGN: Lint = lint("clippy::cast_sign_loss", Group::Pedantic);

pub static RULES: &[Rule] = &[Rule { lints: &[&LOSSLESS, &PRECISION, &WRAP, &TRUNCATION, &SIGN], pass: Pass::Body(casts) }];

fn casts(cx: &mut Cx, tree: &Tree) {
    for k in expr::walk(cx, tree).order {
        let E::Cast(inner) = tree.exprs[k as usize].e else { continue };
        if !written(cx, tree, k) || expr::node(cx, tree, k) != K::Cast {
            continue;
        }
        let inner = expr::unadjusted(tree, inner);
        let (from, to) = (ty(tree, inner), ty(tree, k));
        let (Some(f), Some(t)) = (number(cx, from), number(cx, to)) else { continue };
        lossless(cx, tree, k, inner, f, t);
        precision(cx, tree, k, f, t);
        wrap(cx, tree, k, f, t);
        truncation(cx, tree, k, inner, f, t);
        sign(cx, tree, k, inner, f, t);
    }
}

/// What a primitive number is, as far as casts care.
#[derive(Clone, Copy, PartialEq)]
struct Number {
    name: &'static str,
    bits: u32,
    float: bool,
    signed: bool,
    pointer: bool,
    boolean: bool,
}

fn number(cx: &mut Cx, t: Ty) -> Option<Number> {
    let shown = cx.low.c.show(t);
    let names = ["bool", "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize", "f32", "f64"];
    let name = names.into_iter().find(|&n| n == shown)?;
    let pointer = name.ends_with("size");
    let bits = match name {
        "bool" => 1,
        _ if pointer => 64,
        _ => name[1..].parse().ok()?,
    };
    Some(Number { name, bits, float: name.starts_with('f'), signed: name.starts_with('i'), pointer, boolean: name == "bool" })
}

fn lossless(cx: &mut Cx, tree: &Tree, k: Id, inner: Id, from: Number, to: Number) {
    if expr::in_const(cx) || to.boolean {
        return;
    }
    let lint = if from.boolean {
        !to.float && cx.msrv_is(1, 28)
    } else if from.float {
        to.float && from.bits == 32 && to.bits == 64
    } else if to.float {
        !from.pointer && from.bits < to.bits
    } else {
        !from.pointer && !to.pointer && from.bits < to.bits && !(from.signed && !to.signed)
    };
    if !lint {
        return;
    }
    let (a, node) = expr::at(tree, k);
    let n = cx.ast(a).nodes[node as usize];
    let written = syntax::snippet(cx.low.c.r.s, a, n.b);
    let value = expr::snippet(cx, tree, inner);
    let help = if written == "_" {
        format!("help: use `Into::into` instead: `{value}.into()`")
    } else {
        format!("help: use `{written}::from` instead: `{written}::from({value})`")
    };
    let text = format!("casts from `{}` to `{}` can be expressed infallibly using `From`", from.name, to.name);
    let notes = vec![(NOWHERE, "help: an `as` cast can become silently lossy if the types change in the future".into()), (NOWHERE, help)];
    cx.emit(&LOSSLESS, (a, node), text, notes);
}

fn precision(cx: &mut Cx, tree: &Tree, k: Id, from: Number, to: Number) {
    if from.float || from.boolean || !to.float || !(from.pointer || from.bits >= to.bits) {
        return;
    }
    let mantissa = if to.bits == 64 { 52 } else { 23 };
    let width = if from.pointer {
        "can be up to 64 bits wide depending on the target architecture".to_string()
    } else {
        format!("is {} bits wide", from.bits)
    };
    let (f, t) = (from.name, to.name);
    let text = format!("casting `{f}` to `{t}` may cause a loss of precision (`{f}` {width}, but `{t}`'s mantissa is only {mantissa} bits wide)");
    cx.emit(&PRECISION, expr::at(tree, k), text, vec![]);
}

fn wrap(cx: &mut Cx, tree: &Tree, k: Id, from: Number, to: Number) {
    if from.float || to.float || from.boolean || to.boolean || from.signed || !to.signed {
        return;
    }
    let size = |n: u32| matches!(n, 16 | 32 | 64);
    let pointer = match (from.pointer, to.pointer) {
        (true, true) => None,
        (true, false) if size(to.bits) => Some(to.bits),
        (false, true) if size(from.bits) => Some(from.bits),
        (false, false) if from.bits == to.bits => None,
        _ => return,
    };
    let mut text = format!("casting `{}` to `{}` may wrap around the value", from.name, to.name);
    let mut notes = vec![];
    if let Some(bits) = pointer {
        text = format!("{text} on targets with {bits}-bit wide pointers");
        if bits == 16 {
            notes.push((NOWHERE, "note: `usize` and `isize` may be as small as 16 bits on some platforms".to_string()));
        }
    }
    cx.emit(&WRAP, expr::at(tree, k), text, notes);
}

fn constant_bits(cx: &mut Cx, tree: &Tree, x: Id) -> Option<u32> {
    match expr::constant(cx, tree, x)? {
        Value::Int(_) => expr::int(cx, tree, x).map(|v| 128 - (v as u128).leading_zeros()),
        _ => None,
    }
}

/// The bits that a value needs, given how it was made.
fn needed(cx: &mut Cx, tree: &Tree, x: Id, bits: u32, signed: bool, depth: u32) -> u32 {
    if depth > 8 {
        return bits;
    }
    let x = expr::unadjusted(tree, x);
    if let E::Local(l) = tree.exprs[x as usize].e
        && let Some((p, Some(value))) = expr::let_of(tree, l)
        && !is_mutable(cx, tree, p)
    {
        return needed(cx, tree, value, bits, signed, depth + 1);
    }
    if let E::Cast(y) = tree.exprs[x as usize].e {
        return needed(cx, tree, y, bits, signed, depth + 1);
    }
    if let E::Block(_, Some(end)) = tree.exprs[x as usize].e {
        return needed(cx, tree, end, bits, signed, depth + 1);
    }
    if let Some((op, a, b)) = expr::binary(cx, tree, x) {
        return match op {
            K::Div => needed(cx, tree, a, bits, signed, depth + 1).saturating_sub(if signed { 0 } else { constant_bits(cx, tree, b).map_or(0, |n| n.saturating_sub(1)) }),
            K::Rem => constant_bits(cx, tree, b).unwrap_or(u32::MAX).min(needed(cx, tree, a, bits, signed, depth + 1)),
            K::BitAnd => constant_bits(cx, tree, b)
                .unwrap_or(u32::MAX)
                .min(constant_bits(cx, tree, a).unwrap_or(u32::MAX))
                .min(needed(cx, tree, a, bits, signed, depth + 1))
                .min(needed(cx, tree, b, bits, signed, depth + 1)),
            K::Shr => {
                let by = expr::int(cx, tree, b).map_or(0, |v| v as u32);
                needed(cx, tree, a, bits, signed, depth + 1).saturating_sub(by)
            }
            _ => bits,
        };
    }
    let E::Call(f, ref args) = tree.exprs[x as usize].e else { return bits };
    let args = args.to_vec();
    let Some(d) = cx.called(tree, f) else { return bits };
    match (cx.name(d), &args[..]) {
        ("min", &[a, b]) if !signed => {
            let most = constant_bits(cx, tree, b).unwrap_or(u32::MAX);
            needed(cx, tree, a, bits, signed, depth + 1).min(most)
        }
        ("clamp", &[_, lo, hi]) => match (constant_bits(cx, tree, lo), constant_bits(cx, tree, hi)) {
            (Some(a), Some(b)) => a.max(b),
            _ => bits,
        },
        ("signum", &[_]) => 0,
        _ => bits,
    }
}

fn is_mutable(cx: &Cx, tree: &Tree, p: ftl_types::tree::Pid) -> bool {
    let (a, n) = tree.pat_spans[p as usize];
    let tok = cx.ast(a).nodes[n as usize].tok;
    tok > 0 && cx.text_or(a, tok - 1) == "mut"
}

fn truncation(cx: &mut Cx, tree: &Tree, k: Id, inner: Id, from: Number, to: Number) {
    if from.boolean || to.boolean {
        return;
    }
    let text = if from.float {
        if to.float && !(from.bits == 64 && to.bits == 32) {
            return;
        }
        format!("casting `{}` to `{}` may truncate the value", from.name, to.name)
    } else if to.float {
        return;
    } else {
        let bits = needed(cx, tree, inner, from.bits, from.signed, 0);
        let (lint, suffix) = match (from.pointer, to.pointer) {
            (true, true) | (false, false) => (to.bits < bits, ""),
            (true, false) => (to.bits <= 32, if to.bits == 32 { " on targets with 64-bit wide pointers" } else { "" }),
            (false, true) => (bits == 64, " on targets with 32-bit wide pointers"),
        };
        if !lint {
            return;
        }
        format!("casting `{}` to `{}` may truncate the value{suffix}", from.name, to.name)
    };
    let help = "help: if this is intentional allow the lint with `#[allow(clippy::cast_possible_truncation)]` ...".to_string();
    cx.emit(&TRUNCATION, expr::at(tree, k), text, vec![(NOWHERE, help)]);
}

/// Whether a signed value is surely not negative.
fn positive(cx: &mut Cx, tree: &Tree, x: Id, depth: u32) -> bool {
    if depth > 8 {
        return false;
    }
    let x = expr::unadjusted(tree, x);
    if let Some(v) = expr::int(cx, tree, x) {
        return v >= 0;
    }
    if let Some((op, a, b)) = expr::binary(cx, tree, x) {
        return matches!(op, K::Add | K::Mul | K::Div) && positive(cx, tree, a, depth + 1) && positive(cx, tree, b, depth + 1);
    }
    let E::Call(f, ref args) = tree.exprs[x as usize].e else { return false };
    let args = args.to_vec();
    let Some(d) = cx.called(tree, f) else { return false };
    if cx.crate_of(d) != "core" {
        return false;
    }
    match (cx.name(d), &args[..]) {
        ("checked_abs" | "saturating_abs" | "isqrt" | "checked_isqrt" | "rem_euclid" | "checked_rem_euclid" | "wrapping_rem_euclid", _) => true,
        ("unwrap" | "unwrap_unchecked" | "expect", &[a, ..]) => positive(cx, tree, a, depth + 1),
        ("pow" | "saturating_pow" | "checked_pow", &[_, e]) => expr::int(cx, tree, e).is_some_and(|e| e % 2 == 0),
        _ => false,
    }
}

fn sign(cx: &mut Cx, tree: &Tree, k: Id, inner: Id, from: Number, to: Number) {
    let lint = if from.boolean || to.float || to.signed || to.boolean {
        false
    } else if from.float {
        true
    } else {
        from.signed && !positive(cx, tree, inner, 0)
    };
    if !lint || matches!(cx.kind(ty(tree, k)), Kind::Error) {
        return;
    }
    let text = format!("casting `{}` to `{}` may lose the sign of the value", from.name, to.name);
    cx.emit(&SIGN, expr::at(tree, k), text, vec![]);
}
