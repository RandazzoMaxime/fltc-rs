//! `needless_arbitrary_self_type` and `zero_prefixed_literal`.

use ftl_syntax::Kind as K;
use ftl_syntax::lex::{LIFETIME, NUMBER};

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, exprs, lint};

static SELF_TYPE: Lint = lint("clippy::needless_arbitrary_self_type", Group::Complexity);
static ZERO_PREFIXED: Lint = lint("clippy::zero_prefixed_literal", Group::Complexity);

pub static RULES: &[Rule] = &[
    Rule { lints: &[&SELF_TYPE], pass: Pass::Item(self_type) },
    Rule { lints: &[&ZERO_PREFIXED], pass: Pass::Item(zero_prefixed) },
];

/// `self: Self`, `self: &Self` and `self: &'a mut Self`.
fn self_type(cx: &mut Cx) {
    let def = cx.def(cx.d);
    if def.kind != K::Fn || def.node == 0 || cx.from_macro(def.ast) {
        return;
    }
    let a = def.ast;
    let t = &cx.ast(a).tokens;
    let from = cx.ast(a).nodes[def.node as usize].tok as usize;
    // Up to the end of the parameters: `self` is the first of them.
    let Some(open) = (from..t.kind.len().min(from + 64)).find(|&k| t.kind[k] == b'(') else { return };
    let close = t.data[open] as usize;
    let word = |k: usize| cx.text_or(a, k as u32);
    let mut k = open + 1;
    if word(k) == "mut" {
        k += 1;
    }
    if k + 2 >= close || word(k) != "self" || t.kind[k + 1] != b':' || t.from(k as u32) != 0 {
        return;
    }
    let mut x = k + 2;
    let reference = t.kind[x] == b'&';
    if reference {
        x += 1;
        if t.kind[x] == LIFETIME {
            x += 1;
        }
        if word(x) == "mut" {
            x += 1;
        }
    }
    // Nothing after `Self`, and no `mut self: &Self`, which has another meaning.
    if word(x) != "Self" || !(x + 1 == close || t.kind[x + 1] == b',') || reference && word(k - 1) == "mut" {
        return;
    }
    let at = (u32::MAX, cx.low.c.r.s.token_at(a, k as u32));
    let text = "the type of the `self` parameter does not need to be arbitrary";
    cx.emit_shown(&SELF_TYPE, (a, def.node), at, text, vec![(NOWHERE, "help: remove the type".into())]);
}

/// `010`, which reads as octal and is ten.
fn zero_prefixed(cx: &mut Cx) {
    let mut seen = std::collections::HashSet::new();
    for (a, x) in exprs::own_nodes(cx) {
        let tok = cx.ast(a).nodes[x as usize].tok;
        let t = &cx.ast(a).tokens;
        if t.kind.get(tok as usize) != Some(&NUMBER) || t.from(tok) != 0 || cx.from_macro(a) || !seen.insert((a, tok)) {
            continue;
        }
        let rest = &cx.low.c.r.s.text[t.start[tok as usize] as usize..];
        let bytes = rest.as_bytes();
        if bytes.first() != Some(&b'0') {
            continue;
        }
        let end = rest.find(|c: char| !c.is_ascii_digit() && c != '_').unwrap_or(rest.len());
        let digits = &rest[..end];
        // Not `0x..`, not a float, and not zero itself.
        let float = matches!(bytes.get(end), Some(b'e' | b'E' | b'f')) || bytes.get(end) == Some(&b'.') && bytes.get(end + 1) != Some(&b'.');
        if digits.len() < 2 || float || matches!(bytes.get(1), Some(b'x' | b'o' | b'b')) || digits.bytes().all(|b| b == b'0' || b == b'_') {
            continue;
        }
        let trimmed = digits.trim_start_matches(['0', '_']);
        let notes = vec![(NOWHERE, format!("help: if you mean to use a decimal constant, remove the `0` to avoid confusion: `{trimmed}`"))];
        let at = (u32::MAX, cx.low.c.r.s.token_at(a, tok));
        cx.emit_shown(&ZERO_PREFIXED, (a, x), at, "this is a decimal constant", notes);
    }
}
