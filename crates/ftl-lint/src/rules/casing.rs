//! `non_snake_case`, `non_camel_case_types` and `non_upper_case_globals`.

use ftl_syntax::Kind as K;
use ftl_syntax::ast::Id;
use ftl_syntax::lex::{IDENT, kw};

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static SNAKE: Lint = lint("non_snake_case", Group::Rustc);
static CAMEL: Lint = lint("non_camel_case_types", Group::Rustc);
static UPPER: Lint = lint("non_upper_case_globals", Group::Rustc);

pub static RULES: &[Rule] = &[Rule { lints: &[&SNAKE, &CAMEL, &UPPER], pass: Pass::Item(casing) }];

#[derive(Clone, Copy)]
enum Case {
    Snake,
    Camel,
    Upper,
}

impl Case {
    /// As `rustc_lint::nonstandard_style` judges.
    fn fits(self, name: &str) -> bool {
        match self {
            Case::Snake => {
                let name = name.trim_start_matches('\'').trim_matches('_');
                !name.contains("__") && !name.chars().any(char::is_uppercase)
            }
            Case::Camel => {
                let name = name.trim_matches('_');
                let Some(first) = name.chars().next() else { return true };
                let cased = |c: char| c.is_lowercase() || c.is_uppercase();
                let pairs = name.chars().zip(name.chars().skip(1));
                !first.is_lowercase() && !name.contains("__") && !pairs.into_iter().any(|(a, b)| a == '_' && cased(b) || b == '_' && cased(a))
            }
            Case::Upper => !name.chars().any(char::is_lowercase),
        }
    }
    fn says(self) -> (&'static Lint, &'static str, &'static str) {
        match self {
            Case::Snake => (&SNAKE, "a snake case", "snake case"),
            Case::Camel => (&CAMEL, "an upper camel case", "upper camel case"),
            Case::Upper => (&UPPER, "an upper case", "upper case"),
        }
    }
}

/// Judges the name at a token; `node` is where the attributes that count are around.
fn name(cx: &mut Cx, a: u32, node: Id, tok: u32, what: &str, case: Case) {
    let t = &cx.ast(a).tokens;
    if t.kind.get(tok as usize).is_none_or(|&k| k != IDENT && k != ftl_syntax::lex::LIFETIME) || t.from(tok) != 0 || cx.from_macro(a) {
        return;
    }
    let name = cx.text(a, tok).trim_start_matches("r#");
    if t.data[tok as usize] == kw::self_ || case.fits(name) {
        return;
    }
    let (lint, one, to) = case.says();
    let notes = vec![(NOWHERE, format!("help: convert the identifier to {to}"))];
    cx.emit_at(lint, (a, node), tok, format!("{what} `{name}` should have {one} name"), notes);
}

fn casing(cx: &mut Cx) {
    let def = cx.def(cx.d);
    if def.node == 0 || cx.from_macro(def.ast) {
        return;
    }
    let a = def.ast;
    let ast = cx.ast(a);
    let tok = ast.nodes[def.node as usize].tok;
    let parent = cx.def(def.parent);
    // Names that a trait gives are judged there.
    let given = parent.kind == K::Impl && cx.parts(def.parent)[1] != 0;
    let kept = ["no_mangle", "export_name", "lang"].iter().any(|n| super::must_use::has_attribute(cx, cx.d, n).is_some());
    let item = |cx: &mut Cx, what, case| name(cx, a, def.node, tok, what, case);
    match def.kind {
        K::Fn if !given && !kept => {
            let what = match parent.kind {
                K::Impl => {
                    let params = cx.parts(cx.d)[2];
                    let has_self = params != 0 && ast.list(params).iter().any(|&p| ast.nodes[p as usize].kind == K::SelfParam);
                    if has_self { "method" } else { "associated function" }
                }
                K::Trait => "trait method",
                _ => "function",
            };
            item(cx, what, Case::Snake);
        }
        K::Const if !given => item(cx, if matches!(parent.kind, K::Impl | K::Trait) { "associated constant" } else { "constant" }, Case::Upper),
        K::Static if !kept => item(cx, "static variable", Case::Upper),
        K::Mod => item(cx, "module", Case::Snake),
        K::Struct | K::Union | K::Enum | K::TypeAlias if !given => {
            // `repr(C)` types keep the names of what they stand for.
            if super::must_use::has_attribute(cx, cx.d, "repr").is_none_or(|(a, at)| cx.text_or(a, at + 2) != "C") {
                item(cx, "type", Case::Camel);
            }
        }
        K::Variant => item(cx, "variant", Case::Camel),
        K::Trait => item(cx, "trait", Case::Camel),
        _ => {}
    }
    inside(cx, a, def.node, given);
}

/// Fields, generic parameters and what patterns bind, in the definition but not in other items.
fn inside(cx: &mut Cx, a: u32, node: Id, given: bool) {
    let ast = cx.ast(a);
    let mut found = vec![];
    crate::syntax::walk(ast, node, &mut |x| {
        let n = ast.nodes[x as usize];
        if n.kind == K::With && cx.low.c.r.strip(a, x).is_none() || x != node && super::names::is_item(n.kind) {
            return false;
        }
        match n.kind {
            // The place of one without a name is where its type starts.
            K::Field if n.b == 0 || n.tok != ast.nodes[n.b as usize].tok => found.push((x, n.tok, "structure field", Case::Snake)),
            K::TypeParam => found.push((x, n.tok, "type parameter", Case::Camel)),
            K::ConstParam => found.push((x, n.tok, "const parameter", Case::Upper)),
            K::Bind => found.push((x, n.tok, "variable", Case::Snake)),
            _ => {}
        }
        true
    });
    for (x, tok, what, case) in found {
        let n = ast.nodes[x as usize];
        // A name alone in a pattern may be a constant; the parameters of a trait's methods are named by it.
        if n.kind == K::Bind && (given || !matches!(cx.low.c.r.at(a, x).to(), ftl_resolve::To::Local(_))) {
            continue;
        }
        name(cx, a, x, tok, what, case);
    }
}
