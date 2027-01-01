//! Attributes that say less than they could, or what there is a better way to say.

use ftl_syntax::Kind as K;

use crate::attrs::{self, Attr};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint, syntax};

static CFG_ATTR: Lint = lint("clippy::deprecated_cfg_attr", Group::Complexity);
static CLIPPY_CFG: Lint = lint("clippy::deprecated_clippy_cfg_attr", Group::Suspicious);
static UNNECESSARY: Lint = lint("clippy::unnecessary_clippy_cfg", Group::Suspicious);
static MINIMAL: Lint = lint("clippy::non_minimal_cfg", Group::Style);
static SHOULD_PANIC: Lint = lint("clippy::should_panic_without_expect", Group::Pedantic);
static IGNORE: Lint = lint("clippy::ignore_without_reason", Group::Pedantic);
static INLINE: Lint = lint("clippy::inline_always", Group::Pedantic);
static SEMVER: Lint = lint("clippy::deprecated_semver", Group::Correctness);
static NO_NOTE: Lint = lint("clippy::deprecated_attributes_without_note", Group::Restriction);
static NO_SINCE: Lint = lint("clippy::deprecated_attributes_without_since", Group::Pedantic);
static PACKED: Lint = lint("clippy::repr_packed_without_abi", Group::Suspicious);

pub static RULES: &[Rule] = &[Rule {
    lints: &[&CFG_ATTR, &CLIPPY_CFG, &UNNECESSARY, &MINIMAL, &SHOULD_PANIC, &IGNORE, &INLINE, &SEMVER, &NO_NOTE, &NO_SINCE, &PACKED],
    pass: Pass::Item(other),
}];

fn other(cx: &mut Cx) {
    for a in attrs::of(cx) {
        if a.is_doc(cx) {
            continue;
        }
        cfg(cx, &a);
        if !a.live {
            continue;
        }
        for tok in attrs::holding(cx, a.ast, a.list) {
            if tok > a.open && tok < cx.ast(a.ast).tokens.data[a.open as usize] {
                meaning(cx, &a, tok);
            }
        }
    }
}

/// `cfg` and `cfg_attr`, which are looked at before they are applied.
fn cfg(cx: &mut Cx, a: &Attr) {
    let name = a.name(cx);
    let t = &cx.ast(a.ast).tokens;
    let open = a.open as usize + 2;
    if !matches!(name, "cfg" | "cfg_attr") || t.kind.get(open) != Some(&b'(') {
        return;
    }
    let end = t.data[open] as usize;
    // The predicate is the whole of `cfg`, and what is before the first comma of `cfg_attr`.
    let mut stop = open + 1;
    while stop < end && t.kind[stop] != b',' {
        stop = if t.kind[stop] == b'(' { t.data[stop] as usize + 1 } else { stop + 1 };
    }
    let at = |cx: &Cx, k: usize| (u32::MAX, cx.low.c.r.s.token_at(a.ast, k as u32));
    for k in open + 1..stop {
        let word = cx.text_or(a.ast, k as u32);
        if matches!(word, "any" | "all") && t.kind.get(k + 1) == Some(&b'(') {
            let close = t.data[k + 1] as usize;
            let mut parts = usize::from(close > k + 2);
            let mut j = k + 2;
            while j < close {
                if t.kind[j] == b',' && j + 1 < close {
                    parts += 1;
                }
                j = if t.kind[j] == b'(' { t.data[j] as usize + 1 } else { j + 1 };
            }
            // `cfg` itself is what is linted, not `cfg_attr`.
            if name == "cfg" && parts == 1 {
                cx.emit_shown(&MINIMAL, a.at(), at(cx, k), "unneeded sub `cfg` when there is only one condition", vec![]);
            } else if name == "cfg" && parts == 0 && word == "all" {
                cx.emit_shown(&MINIMAL, a.at(), at(cx, k), "unneeded sub `cfg` when there is no condition", vec![]);
            }
        }
        if word == "feature" && t.kind.get(k + 1) == Some(&b'=') && cx.low.c.r.s.token_text(a.ast, k as u32 + 2) == "\"cargo-clippy\"" {
            let help = "help: replace with: `clippy`";
            cx.emit_shown(&CLIPPY_CFG, a.at(), at(cx, k), "`feature = \"cargo-clippy\"` was replaced by `clippy`", vec![(NOWHERE, help.into())]);
        }
    }
    if name != "cfg_attr" || stop >= end {
        return;
    }
    let behind = stop + 1;
    let first = cx.text_or(a.ast, open as u32 + 1);
    if first == "rustfmt" && stop == open + 2 {
        let mut k = behind;
        while t.kind.get(k + 1) == Some(&b':') {
            k += 3;
        }
        if matches!(cx.text_or(a.ast, k as u32), "skip" | "rustfmt_skip") && !a.inner(cx) && cx.settings.msrv_is(1, 30) {
            let notes = vec![(NOWHERE, "help: use: `#[rustfmt::skip]`".into())];
            cx.emit_shown(&CFG_ATTR, a.at(), a.start(cx), "`cfg_attr` is deprecated for rustfmt and got replaced by tool attributes", notes);
        }
    } else if first == "clippy" && stop == open + 2 {
        let level = cx.text_or(a.ast, behind as u32);
        if matches!(level, "allow" | "warn" | "deny" | "forbid" | "expect") && t.kind.get(behind + 1) == Some(&b'(') {
            let close = t.data[behind + 1] as usize;
            let of_clippy: Vec<usize> = (behind + 2..close).filter(|&k| cx.text_or(a.ast, k as u32) == "clippy" && t.kind.get(k + 1) == Some(&b':')).collect();
            let all = (behind + 2..close).filter(|&k| t.kind[k] == b',' && k + 1 < close).count() + usize::from(close > behind + 2);
            if let Some(&one) = of_clippy.first() {
                let place = if of_clippy.len() == all { a.start(cx) } else { at(cx, one) };
                cx.emit_shown(&UNNECESSARY, a.at(), place, "no need to put clippy lints behind a `clippy` cfg", vec![]);
            }
        }
    }
}

    /// The words of `name(..)` that have a value, and that value.
fn fields<'a>(cx: &Cx<'_, 'a>, a: &Attr, tok: u32, next: u8) -> Vec<(&'a str, u32)> {
        let t = &cx.ast(a.ast).tokens;
        let mut out = vec![];
        if next == b'(' {
            let end = t.data[tok as usize + 1] as usize;
            let mut k = tok as usize + 2;
            while k < end {
                if t.kind.get(k + 1) == Some(&b'=') {
                    out.push((cx.text_or(a.ast, k as u32), k as u32));
                }
                k = if t.kind[k] == b'(' { t.data[k] as usize + 1 } else { k + 1 };
            }
        }
        out
}

/// What the attribute at the name `tok` says.
fn meaning(cx: &mut Cx, a: &Attr, tok: u32) {
    let name = cx.text(a.ast, tok);
    let t = &cx.ast(a.ast).tokens;
    let next = t.kind.get(tok as usize + 1).copied().unwrap_or(0);
    match name {
        "should_panic" if next != b'=' && !fields(cx, a, tok, next).iter().any(|f| f.0 == "expected") => {
            let help = "help: consider specifying the expected panic: `#[should_panic(expected = /* panic message */)]`";
            cx.emit_shown(&SHOULD_PANIC, a.at(), a.start(cx), "#[should_panic] attribute without a reason", vec![(NOWHERE, help.into())]);
        }
        "ignore" if next != b'=' => {
            cx.emit_shown(&IGNORE, a.at(), a.start(cx), "`#[ignore]` without reason", vec![(NOWHERE, "help: add a reason with `= \"..\"`".into())]);
        }
        "deprecated" => {
            let fields = fields(cx, a, tok, next);
            if let Some(&(_, k)) = fields.iter().find(|f| f.0 == "since") {
                let value = cx.low.c.r.s.token_text(a.ast, k + 2).trim_matches('"');
                if value != "TBD" && !semver(value) {
                    let at = (u32::MAX, cx.low.c.r.s.token_at(a.ast, k));
                    cx.emit_shown(&SEMVER, a.at(), at, "the since field must contain a semver-compliant version", vec![]);
                }
            }
            if next != b'=' && !fields.iter().any(|f| f.0 == "note") {
                cx.emit_shown(&NO_NOTE, a.at(), a.start(cx), "`deprecated` attribute without note could be confusing", vec![(NOWHERE, "help: add a note".into())]);
            }
            if !fields.iter().any(|f| f.0 == "since") {
                let text = "`deprecated` attribute without specifying what version of the crate deprecated the item";
                cx.emit_shown(&NO_SINCE, a.at(), a.start(cx), text, vec![(NOWHERE, "help: add a version".into())]);
            }
        }
        "repr" if next == b'(' => {
            let end = t.data[tok as usize + 1];
            let words: Vec<&str> = (tok + 2..end).map(|k| cx.text_or(a.ast, k)).collect();
            if words.contains(&"packed") && !words.contains(&"C") && !words.contains(&"Rust") && cx.settings.msrv_is(1, 41) {
                let help = "help: qualify the desired ABI explicitly via `#[repr(C, packed)]` or `#[repr(Rust, packed)]`";
                cx.emit(&PACKED, a.at(), "item uses `packed` representation without ABI-qualification", vec![(NOWHERE, help.into())]);
            }
        }
        "inline" if next == b'(' && cx.text_or(a.ast, tok + 2) == "always" && runs(cx, a) => {
            let at = (u32::MAX, cx.low.c.r.s.token_at(a.ast, a.open - 1));
            let text = format!("you have declared `#[inline(always)]` on `{}`. This is usually a bad idea", cx.name(cx.d));
            cx.emit_shown(&INLINE, a.at(), at, text, vec![]);
        }
        _ => {}
    }
}

/// `1.2.3`, with what may follow.
fn semver(v: &str) -> bool {
    let core = v.split(['-', '+']).next().unwrap_or("");
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) && (p.len() == 1 || !p.starts_with('0')))
}

/// Whether the attribute is on the function, and the function does more than stop.
fn runs(cx: &Cx, a: &Attr) -> bool {
    let def = cx.def(cx.d);
    if def.kind != K::Fn || a.on != def.node {
        return false;
    }
    let body = cx.parts(cx.d)[4];
    if body == 0 {
        return true;
    }
    let ast = cx.ast(def.ast);
    let n = ast.nodes[body as usize];
    if n.kind != K::Block || n.a == 0 {
        return false;
    }
    let Some(&first) = ast.list(n.a).first() else { return false };
    let stops = matches!(syntax::snippet(cx.low.c.r.s, def.ast, first).split(['!', ' ', ';']).next(), Some("panic" | "unreachable" | "return" | "break"));
    !stops || syntax::snippet(cx.low.c.r.s, def.ast, first).starts_with("return ")
}
