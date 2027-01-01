//! Attributes that set the levels of lints.

use crate::attrs::{self, Attr};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static ALLOW: Lint = lint("clippy::allow_attributes", Group::Restriction);
static NO_REASON: Lint = lint("clippy::allow_attributes_without_reason", Group::Restriction);
static BLANKET: Lint = lint("clippy::blanket_clippy_restriction_lints", Group::Suspicious);
static DUPLICATED: Lint = lint("clippy::duplicated_attributes", Group::Suspicious);
static MIXED: Lint = lint("clippy::mixed_attributes_style", Group::Style);

pub static RULES: &[Rule] = &[Rule { lints: &[&ALLOW, &NO_REASON, &BLANKET, &DUPLICATED, &MIXED], pass: Pass::Item(levels) }];

fn levels(cx: &mut Cx) {
    let mut all = attrs::of(cx);
    all.retain(|a| a.live);
    if all.is_empty() {
        return;
    }
    let reasons = cx.settings.msrv_is(1, 81);
    let mut seen: Vec<(u32, u32, String)> = vec![];
    for a in &all {
        if a.is_doc(cx) {
            continue;
        }
        let t = &cx.ast(a.ast).tokens;
        for tok in attrs::holding(cx, a.ast, a.list) {
            // The list is shared: each attribute once.
            if tok <= a.open || tok >= t.data[a.open as usize] {
                continue;
            }
            let name = cx.text(a.ast, tok);
            if !matches!(name, "allow" | "expect" | "warn" | "deny" | "forbid") || t.kind.get(tok as usize + 1) != Some(&b'(') {
                continue;
            }
            let at_name = (u32::MAX, cx.low.c.r.s.token_at(a.ast, tok));
            if name == "allow" && reasons && !a.inner(cx) {
                cx.emit_shown(&ALLOW, a.at(), at_name, "#[allow] attribute found", vec![(NOWHERE, "help: replace it with: `expect`".into())]);
            }
            let items = items(cx, a, tok + 1);
            if matches!(name, "allow" | "expect") && reasons && items.last().is_none_or(|i| !i.0.starts_with("reason=")) {
                let help = "help: try adding a reason at the end with `, reason = \"..\"`";
                cx.emit_shown(&NO_REASON, a.at(), a.start(cx), format!("`{name}` attribute without specifying a reason"), vec![(NOWHERE, help.into())]);
            }
            for (word, first) in items {
                if word.starts_with("reason=") {
                    continue;
                }
                let at = (u32::MAX, cx.low.c.r.s.token_at(a.ast, first));
                if word == "clippy::restriction" && name != "allow" {
                    let help = "help: enable the restriction lints you need individually";
                    cx.emit_shown(&BLANKET, a.at(), at, "`clippy::restriction` is not meant to be enabled as a group", vec![(NOWHERE, help.into())]);
                }
                let key = (a.on, a.ast, format!("{name}:{word}"));
                if seen.contains(&key) {
                    cx.emit_shown(&DUPLICATED, a.at(), at, "duplicated attribute", vec![(at, "help: remove this attribute".into())]);
                } else {
                    seen.push(key);
                }
            }
        }
    }
    // Those inside of the body of a function are on the function.
    let def = cx.def(cx.d);
    if def.kind == ftl_syntax::Kind::Fn && def.node != 0 {
        let body = attrs::unwrap(cx.ast(def.ast), cx.parts(cx.d)[4]);
        for a in &mut all {
            if a.on == body && a.inner(cx) {
                a.on = def.node;
            }
        }
    }
    mixed(cx, &all);
}

/// The parts between the commas of the bracket at `open`, without spaces, and their first tokens.
fn items(cx: &Cx, a: &Attr, open: u32) -> Vec<(String, u32)> {
    let t = &cx.ast(a.ast).tokens;
    let end = t.data[open as usize] as usize;
    let mut out = vec![];
    let (mut word, mut first, mut k) = (String::new(), open + 1, open as usize + 1);
    while k < end {
        if t.kind[k] == b',' {
            out.push((std::mem::take(&mut word), first));
            first = k as u32 + 1;
        } else {
            word.push_str(cx.low.c.r.s.token_text(a.ast, k as u32));
        }
        k += 1;
    }
    if !word.is_empty() {
        out.push((word, first));
    }
    out
}

/// The same attribute both outside and inside of what it is on.
fn mixed(cx: &mut Cx, all: &[Attr]) {
    let mut done = vec![];
    for a in all {
        if done.contains(&a.on) {
            continue;
        }
        let path = |cx: &Cx, a: &Attr| {
            if a.is_doc(cx) {
                return "doc".to_string();
            }
            let t = &cx.ast(a.ast).tokens;
            let mut k = a.open + 1;
            let mut out = cx.text_or(a.ast, k).to_string();
            while t.kind.get(k as usize + 1) == Some(&b':') {
                k += 3;
                out = out + "::" + cx.text_or(a.ast, k);
            }
            out
        };
        // Those of one file: what is in another one has another tree.
        let here: Vec<&Attr> = all.iter().filter(|b| b.on == a.on && b.ast == a.ast).collect();
        let outer: Vec<String> = here.iter().filter(|b| !b.inner(cx)).map(|b| path(cx, b)).collect();
        if here.iter().any(|b| b.inner(cx) && outer.contains(&path(cx, b))) {
            done.push(a.on);
            let first = here[0];
            cx.emit_shown(&MIXED, first.at(), first.start(cx), "item has both inner and outer attributes", vec![]);
        }
    }
}
