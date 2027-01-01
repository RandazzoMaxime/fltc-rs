//! Calls on strings and characters that there is a shorter one for.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::{CHAR, STR};

use crate::rules::mutil::*;
use crate::{Cx, Group, Lint, Pass, Rule, lint};
use crate::rules::m_str_b::*;

pub(super) static ADD_STR: Lint = lint("clippy::single_char_add_str", Group::Style);

pub(super) static EXTEND_CHARS: Lint = lint("clippy::string_extend_chars", Group::Style);

pub(super) static REPEAT_ONCE: Lint = lint("clippy::repeat_once", Group::Complexity);

pub(super) static STR_REPEAT: Lint = lint("clippy::manual_str_repeat", Group::Perf);

pub(super) static TRIM_SPLIT: Lint = lint("clippy::trim_split_whitespace", Group::Style);

pub(super) static SUSPICIOUS_SPLITN: Lint = lint("clippy::suspicious_splitn", Group::Correctness);

pub(super) static NEEDLESS_SPLITN: Lint = lint("clippy::needless_splitn", Group::Complexity);

pub(super) static SPLIT_ONCE: Lint = lint("clippy::manual_split_once", Group::Complexity);

pub(super) static IS_DIGIT: Lint = lint("clippy::is_digit_ascii_radix", Group::Style);

pub(super) static NO_EFFECT: Lint = lint("clippy::no_effect_replace", Group::Suspicious);

pub(super) static SLICED_BYTES: Lint = lint("clippy::sliced_string_as_bytes", Group::Perf);

pub(super) static NEEDLESS_BYTES: Lint = lint("clippy::needless_as_bytes", Group::Complexity);

pub(super) static REDUNDANT_AS_STR: Lint = lint("clippy::redundant_as_str", Group::Complexity);

pub(super) static UNNECESSARY_JOIN: Lint = lint("clippy::unnecessary_join", Group::Pedantic);

pub(super) static ABSOLUTE_JOIN: Lint = lint("clippy::join_absolute_paths", Group::Suspicious);

pub(super) static NEXT_CMP: Lint = lint("clippy::chars_next_cmp", Group::Style);

pub(super) static LAST_CMP: Lint = lint("clippy::chars_last_cmp", Group::Style);

pub static RULES: &[Rule] = &[Rule {
    lints: &[
        &ADD_STR, &EXTEND_CHARS, &REPEAT_ONCE, &STR_REPEAT, &TRIM_SPLIT, &SUSPICIOUS_SPLITN, &NEEDLESS_SPLITN, &SPLIT_ONCE, &IS_DIGIT, &NO_EFFECT,
        &SLICED_BYTES, &NEEDLESS_BYTES, &REDUNDANT_AS_STR, &UNNECESSARY_JOIN, &ABSOLUTE_JOIN, &NEXT_CMP, &LAST_CMP,
    ],
    pass: Pass::Body(strings),
}];

pub(super) fn strings(cx: &mut Cx, tree: &Tree) {
    let mut up = None;
    for k in 0..tree.exprs.len() as Id {
        comparison(cx, tree, k);
        let Some(m) = mcall(cx, tree, k) else { continue };
        if !m.std {
            continue;
        }
        match (m.of, m.name, m.args.len()) {
            ("String", "push_str", 1) => add_str(cx, tree, &m, "push", m.args[0]),
            ("String", "insert_str", 2) => add_str(cx, tree, &m, "insert", m.args[1]),
            ("Extend", "extend", 1) => extend_chars(cx, tree, &m),
            ("str", "repeat", 1) | ("slice", "repeat", 1) => repeat_once(cx, tree, &m),
            ("Iterator", "collect", 0) => str_repeat(cx, tree, &m),
            ("str", "split_whitespace", 0) => {
                if let Some(f) = inner(cx, tree, &m)
                    && f.is("str", f.name)
                    && matches!(f.name, "trim" | "trim_start" | "trim_end")
                {
                    let msg = format!("found call to `str::{}` before `str::split_whitespace`", f.name);
                    cx.emit(&TRIM_SPLIT, f.name_at, msg, vec![(crate::NOWHERE, format!("help: remove `{}()`", f.name))]);
                }
            }
            ("str" | "slice", "splitn" | "rsplitn" | "splitn_mut" | "rsplitn_mut", 2) => splitn(cx, tree, &m, &mut up),
            ("char", "is_digit", 1) if msrv(cx, 1, 24) => {
                let radix = lit_int(tree, m.args[0]);
                let to = match radix {
                    Some(10) => "is_ascii_digit",
                    Some(16) => "is_ascii_hexdigit",
                    _ => continue,
                };
                let msg = format!("use of `char::is_digit` with literal radix of {}", radix.unwrap_or(0));
                cx.emit(&IS_DIGIT, m.at, msg, vec![(crate::NOWHERE, format!("help: try `.{to}()`"))]);
            }
            ("str", "replace" | "replacen", _) => {
                let (from, to) = (m.args[0], m.args[1]);
                let literal = |x: Id| match tree.exprs[strip(tree, x) as usize].e {
                    E::Str(ref s) => Some(s.to_vec()),
                    E::Int(n) if ty(tree, x) == CHAR => char::from_u32(n.get() as u32).map(|c| c.to_string().into_bytes()),
                    _ => None,
                };
                let written = literal(from).is_some_and(|a| lit_str(tree, to).is_some_and(|b| a == b));
                if written || same(cx, tree, from, to) {
                    cx.emit(&NO_EFFECT, m.at, "replacing text with itself", vec![]);
                }
            }
            ("str", "as_bytes", 0) => sliced_bytes(cx, tree, &m),
            ("str" | "String", "len" | "is_empty", 0) => {
                if let Some(f) = inner(cx, tree, &m)
                    && f.std
                    && f.args.is_empty()
                    && matches!(f.name, "as_bytes" | "bytes")
                    && matches!(peeled(cx, ty(tree, f.recv)), "str" | "String")
                {
                    cx.emit(&NEEDLESS_BYTES, m.at, format!("needless call to `{}`", f.name), vec![]);
                }
            }
            ("slice" | "ExactSizeIterator", "len" | "is_empty", 0) => {
                if let Some(f) = inner(cx, tree, &m)
                    && f.std
                    && f.args.is_empty()
                    && matches!(f.name, "as_bytes" | "bytes")
                    && matches!(peeled(cx, ty(tree, f.recv)), "str" | "String")
                {
                    cx.emit(&NEEDLESS_BYTES, m.at, format!("needless call to `{}`", f.name), vec![]);
                }
            }
            ("slice", "join", 1) | ("Join", "join", 1) => join(cx, tree, &m),
            ("Path", "join", 1) => absolute_join(cx, tree, &m),
            _ => {}
        }
        if m.name == "as_bytes" || m.name == "is_empty" {
            redundant_as_str(cx, tree, &m);
        }
    }
}

/// A string literal of one character as the character.
pub(super) fn one_char(tree: &Tree, x: Id) -> Option<char> {
    let E::Str(ref s) = tree.exprs[x as usize].e else { return None };
    let mut chars = std::str::from_utf8(s).ok()?.chars();
    chars.next().filter(|_| chars.next().is_none())
}

pub(super) fn add_str<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>, short: &str, arg: Id) {
    if one_char(tree, arg).is_some() && node_kind(cx, tree.spans[arg as usize]) != K::Path {
        cx.emit(&ADD_STR, m.at, format!("calling `{short}_str()` using a single-character string literal"), vec![]);
        return;
    }
    let mut x = arg;
    while let E::Ref(_, y) | E::Coerce(y) | E::Deref(y) | E::OverDeref(y) = tree.exprs[x as usize].e {
        x = y;
    }
    if let Some(c) = mcall(cx, tree, x)
        && c.name == "to_string"
        && c.args.is_empty()
        && peeled(cx, ty(tree, c.recv)) == "char"
    {
        cx.emit(&ADD_STR, m.at, format!("calling `{short}_str()` using a single-character converted to string"), vec![]);
    }
}

pub(super) fn extend_chars<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    if peeled(cx, ty(tree, m.recv)) != "String" {
        return;
    }
    let Some(c) = mcall(cx, tree, m.args[0]) else { return };
    if c.name != "chars" || !c.args.is_empty() || !matches!(peeled(cx, ty(tree, c.recv)), "str" | "String") {
        return;
    }
    cx.emit(&EXTEND_CHARS, m.at, "calling `.extend(_.chars())`", vec![]);
}

pub(super) fn repeat_once<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    if lit_int(tree, m.args[0]) != Some(1) {
        return;
    }
    let t = cx.peel(ty(tree, m.recv));
    let (msg, help) = match kind_name(cx, t) {
        "str" => ("calling `repeat(1)` on str", "help: consider using `.to_string()` instead"),
        "slice" | "array" | "Vec" => ("calling `repeat(1)` on slice", "help: consider using `.to_vec()` instead"),
        "String" => ("calling `repeat(1)` on a string literal", "help: consider using `.clone()` instead"),
        _ => return,
    };
    cx.emit(&REPEAT_ONCE, m.at, msg, vec![(crate::NOWHERE, help.into())]);
}

pub(super) fn str_repeat<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    if peeled(cx, ty(tree, m.k)) != "String" {
        return;
    }
    let Some(take) = inner(cx, tree, m) else { return };
    if !take.is("Iterator", "take") || !msrv(cx, 1, 16) {
        return;
    }
    let repeated = take.recv;
    let Some((d, &[x])) = path_call(cx, tree, repeated) else { return };
    if std_name(cx, d) != "repeat" || cx.name(cx.parent(d)) != "sources" && cx.name(cx.parent(d)) != "repeat" {
        return;
    }
    let t = ty(tree, x);
    let is = match tree.exprs[x as usize].e {
        E::Str(_) => true,
        E::Int(_) if t == CHAR => true,
        _ => {
            let p = cx.peel(t);
            p == STR || kind_name(cx, p) == "String" || matches!(std_adt(cx, t), "Box" | "Cow") && adt_args(cx, t).contains(&STR)
        }
    };
    if is && !in_macro(cx, tree, x) {
        cx.emit(&STR_REPEAT, m.at, "manual implementation of `str::repeat` using iterators", vec![]);
    }
}
