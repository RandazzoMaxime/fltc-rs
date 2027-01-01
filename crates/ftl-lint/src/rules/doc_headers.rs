//! The sections that the documentation of what others see should have: `# Errors`, `# Panics`, `# Safety`.

use std::collections::HashMap;

use ftl_syntax::Kind as K;
use ftl_syntax::parse::qual;
use ftl_types::tree::{E, Tree};
use ftl_types::ty::{Kind, Ty};

use crate::docs::{self, Block};
use crate::exports::Exports;
use crate::{At, Cx, Fact, Group, Lint, MethodOf, Pass, Rule, attrs, exprs, lint, macros, syntax};

static ERRORS: Lint = lint("clippy::missing_errors_doc", Group::Pedantic);
static PANICS: Lint = lint("clippy::missing_panics_doc", Group::Pedantic);
static SAFETY: Lint = lint("clippy::missing_safety_doc", Group::Style);
static UNNECESSARY: Lint = lint("clippy::unnecessary_safety_doc", Group::Restriction);

const LINTS: &[&Lint] = &[&ERRORS, &PANICS, &SAFETY, &UNNECESSARY];

pub static RULES: &[Rule] = &[
    Rule { lints: &[], pass: Pass::Item(documented) },
    Rule { lints: &[], pass: Pass::Body(panics) },
    Rule { lints: LINTS, pass: Pass::Finish(headers) },
];

/// A function that is no part of the implementation of a trait, or a trait.
fn candidate(cx: &Cx) -> bool {
    let def = cx.def(cx.d);
    let parent = cx.def(def.parent);
    def.node != 0
        && !cx.from_macro(def.ast)
        && match def.kind {
            K::Trait => true,
            K::Fn => !(parent.kind == K::Impl && cx.parts(def.parent)[1] != 0),
            _ => false,
        }
}

/// What the documentation of a definition says: that of the headings.
fn documented(cx: &mut Cx) {
    if !candidate(cx) {
        return;
    }
    let def = cx.def(cx.d);
    let at = (def.ast, def.node);
    if !LINTS.iter().any(|l| cx.wants(l, at)) {
        return;
    }
    let mine: Vec<_> = attrs::of(cx).into_iter().filter(|a| a.on == def.node && a.live).collect();
    let s = cx.low.c.r.s;
    for a in &mine {
        let start = cx.ast(a.ast).tokens.start[a.open as usize] as usize;
        if a.is_doc(cx) && !a.inner(cx) && s.text[start..].starts_with("///!") {
            return;
        }
    }
    let Some(lines) = docs::lines(cx, &mine) else { return };
    let mut found = [false; 3];
    for p in docs::parts(&lines).iter().filter(|p| p.block == Block::Heading) {
        match p.text.trim().trim_matches(['*', '_']) {
            "Safety" | "SAFETY" | "Implementation safety" | "Implementation Safety" => found[0] = true,
            "Errors" => found[1] = true,
            "Panics" => found[2] = true,
            _ => {}
        }
    }
    let [safety, errors, panics] = found;
    let parts = cx.parts(cx.d);
    let (unsafe_, fails) = if def.kind == K::Fn {
        let ret = cx.low.c.sig(cx.d).ret;
        // What an `async fn` returns is only known with its body.
        let fails = if parts[5] & qual::ASYNC != 0 {
            let written = if parts[3] == 0 { "" } else { syntax::snippet(cx.low.c.r.s, def.ast, parts[3]) };
            written.split('<').next().is_some_and(|w| w.trim_end().ends_with("Result")) && !written.contains('!')
        } else {
            fallible(cx, ret)
        };
        (parts[5] & qual::UNSAFE != 0, fails)
    } else {
        (parts[4] & qual::UNSAFE != 0, false)
    };
    let mut flags = String::new();
    if unsafe_ && !safety {
        flags.push('s');
    }
    if !unsafe_ && safety {
        flags.push('u');
    }
    if fails && !errors {
        flags.push('e');
    }
    if def.kind == K::Fn && !panics {
        flags.push('p');
    }
    if !flags.is_empty() {
        cx.fact(format!("docfn {flags}"));
    }
}

/// Whether it is a `Result` that may be an error.
fn fallible(cx: &Cx, t: Ty) -> bool {
    let Kind::Adt(_, args) = cx.kind(t) else { return false };
    let never = |e| match cx.kind(e) {
        Kind::Never => true,
        // An enum without variants.
        Kind::Adt(d, _) => cx.def(d).kind == K::Enum && (cx.parts(d)[2] == 0 || cx.ast(cx.def(d).ast).list(cx.parts(d)[2]).is_empty()),
        _ => false,
    };
    matches!(cx.adt(t), Some(("Result", "core"))) && cx.low.c.t.get(args).get(1).is_some_and(|&e| !never(e))
}

/// The first place of a body that may panic.
fn panics(cx: &mut Cx, tree: &Tree) {
    if cx.derived(cx.def(cx.d).ast) {
        return;
    }
    if cx.def(cx.d).kind != K::Fn || !candidate(cx) {
        return;
    }
    let def = cx.def(cx.d);
    if !cx.wants(&PANICS, (def.ast, def.node)) {
        return;
    }
    let mut found: Option<(u32, At)> = None;
    let mut see = |cx: &mut Cx, at: At| {
        // Where it is allowed it does not count.
        if !cx.suppresses(&PANICS, at) {
            let pos = cx.low.c.r.s.token_at(at.0, cx.ast(at.0).nodes[at.1 as usize].tok);
            if found.is_none_or(|f| pos < f.0) {
                found = Some((pos, at));
            }
        }
    };
    for c in macros::calls(cx, tree) {
        if c.outer && ["panic", "panic_2015", "panic_2021", "assert", "assert_eq", "assert_ne"].iter().any(|n| c.std(n)) {
            see(cx, c.at);
        }
    }
    let constant = exprs::constant(tree);
    for (k, x) in tree.exprs.iter().enumerate() {
        let at = tree.spans[k];
        if constant.contains(&at) {
            continue;
        }
        let E::Call(f, _) = x.e else { continue };
        if cx.from_macro(at.0) {
            continue;
        }
        let Some(d) = cx.called(tree, f) else { continue };
        if !matches!(cx.name(d), "unwrap" | "expect") {
            continue;
        }
        let Some(MethodOf::Type(this)) = cx.method_of(d) else { continue };
        if matches!(cx.adt(this), Some(("Option" | "Result", "core"))) {
            see(cx, at);
        }
    }
    if let Some((_, at)) = found {
        cx.fact(format!("panics {} {}", at.0, at.1));
    }
}

/// `#[doc(hidden)]`, on it or on what it is in.
fn hidden(cx: &Cx, mut d: u32) -> bool {
    while d != 0 && cx.def(d).krate == cx.krate() {
        let def = cx.def(d);
        let ast = cx.ast(def.ast);
        if crate::around(cx, def.ast, def.node).into_iter().any(|list| {
            ast.list(list).iter().any(|&x| {
                let tok = ast.nodes[x as usize].tok;
                cx.text_or(def.ast, tok + 1) == "doc" && cx.text_or(def.ast, tok + 3) == "hidden"
            })
        }) {
            return true;
        }
        d = cx.parent(d);
    }
    false
}

fn headers(cx: &mut Cx, facts: &[Fact]) {
    let panicking: HashMap<u32, At> = facts
        .iter()
        .filter_map(|f| {
            let (a, x) = f.text.strip_prefix("panics ")?.split_once(' ')?;
            Some((f.def, (a.parse().ok()?, x.parse().ok()?)))
        })
        .collect();
    let mut exports = Exports::new(cx, facts).as_library();
    let root = cx.low.c.r.roots[cx.krate() as usize];
    for f in facts {
        let Some(flags) = f.text.strip_prefix("docfn ") else { continue };
        let d = f.def;
        let def = cx.def(d);
        if !cx.settings.private_items && (!exports.has(cx, d) || hidden(cx, d)) {
            continue;
        }
        if def.parent == root && cx.name(d) == "main" {
            continue;
        }
        let v = Exports::visibility(cx, d);
        let at = (def.ast, if v != 0 { v } else { def.node });
        for flag in flags.chars() {
            match flag {
                's' => {
                    let text = if def.kind == K::Trait { "docs for unsafe trait missing `# Safety` section" } else { "unsafe function's docs are missing a `# Safety` section" };
                    cx.emit_in(d, &SAFETY, at, text, vec![]);
                }
                'u' => {
                    let text = if def.kind == K::Trait { "docs for safe trait have unnecessary `# Safety` section" } else { "safe function's docs have unnecessary `# Safety` section" };
                    cx.emit_in(d, &UNNECESSARY, at, text, vec![]);
                }
                'e' => cx.emit_in(d, &ERRORS, at, "docs for function returning `Result` missing `# Errors` section", vec![]),
                _ => {
                    if let Some(&place) = panicking.get(&d) {
                        let notes = vec![(place, "note: first possible panic found here".into())];
                        cx.emit_in(d, &PANICS, at, "docs for function which may panic missing `# Panics` section", notes);
                    }
                }
            }
        }
    }
}
