//! How visibility, lifetimes, patterns and branches are written.

use ftl_syntax::Kind as K;
use ftl_syntax::lex::IDENT;

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, exprs, lint};

static SELF_PUB: Lint = lint("clippy::needless_pub_self", Group::Style);
static WITHOUT: Lint = lint("clippy::pub_without_shorthand", Group::Restriction);
static WITH: Lint = lint("clippy::pub_with_shorthand", Group::Restriction);
static ELSE_IF: Lint = lint("clippy::else_if_without_else", Group::Restriction);
static MIXED: Lint = lint("clippy::partial_pub_fields", Group::Restriction);
static REF: Lint = lint("clippy::ref_patterns", Group::Restriction);
static LIFETIME: Lint = lint("clippy::single_char_lifetime_names", Group::Restriction);
static FIELD_WILD: Lint = lint("clippy::unneeded_field_pattern", Group::Restriction);
static QUESTION: Lint = lint("clippy::question_mark_used", Group::Restriction);
static INSIDE: Lint = lint("clippy::semicolon_inside_block", Group::Restriction);
static OUTSIDE: Lint = lint("clippy::semicolon_outside_block", Group::Restriction);

pub static RULES: &[Rule] = &[Rule {
    lints: &[&SELF_PUB, &WITHOUT, &WITH, &ELSE_IF, &MIXED, &REF, &LIFETIME, &FIELD_WILD, &QUESTION, &INSIDE, &OUTSIDE],
    pass: Pass::Item(written),
}];

fn written(cx: &mut Cx) {
    let nodes = exprs::own_nodes(cx);
    // Only items have a lint on how their visibility is written, not fields or what is in an `impl`.
    let in_impl = matches!(cx.def(cx.def(cx.d).parent).kind, K::Impl) && cx.def(cx.d).kind != K::Impl;
    let mut of_fields = std::collections::HashSet::new();
    for (a, x) in nodes {
        let ast = cx.ast(a);
        let n = ast.nodes[x as usize];
        let at = (a, x);
        match n.kind {
            K::Field => _ = of_fields.insert((a, n.a)),
            K::Vis if n.a != 0 && !in_impl && !of_fields.contains(&(a, x)) => visibility(cx, a, x, n.a),
            K::If => {
                let parts = ast.list(n.a);
                if let Some(&other) = parts.get(2).filter(|&&e| e != 0)
                    && ast.nodes[other as usize].kind == K::If
                    && ast.list(ast.nodes[other as usize].a).get(2).is_none_or(|&e| e == 0)
                {
                    let text = "`if` expression with an `else if`, but without a final `else`";
                    cx.emit(&ELSE_IF, (a, other), text, vec![(NOWHERE, "help: add an `else` block here".into())]);
                }
            }
            K::Struct => mixed(cx, a, x),
            K::Bind if n.b & 1 != 0 && !automatically_derived(cx) => {
                let mut tok = n.tok;
                while tok > 0 && cx.text_or(a, tok) != "ref" {
                    tok -= 1;
                }
                let shown = (u32::MAX, cx.low.c.r.s.token_at(a, tok));
                cx.emit_shown(&REF, at, shown, "usage of ref pattern", vec![(NOWHERE, "help: consider using `&` for clarity instead".into())]);
            }
            K::LifetimeParam if cx.low.c.r.s.token_text(a, n.tok).len() <= 2 => {
                cx.emit(&LIFETIME, at, "single-character lifetime names are likely uninformative", vec![(NOWHERE, "help: use a more informative name".into())]);
            }
            K::StructPat => fields(cx, a, x),
            K::Try => {
                let shown = exprs::start(cx, a, x);
                cx.emit_shown(&QUESTION, at, shown, "the `?` operator was used", vec![(NOWHERE, "help: consider using a custom macro or match expression".into())]);
            }
            K::Block if n.a != 0 => semicolons(cx, a, x),
            _ => {}
        }
    }
}

fn automatically_derived(cx: &Cx) -> bool {
    let def = cx.def(cx.def(cx.d).parent);
    let mut found = false;
    if def.attrs != 0 {
        let ast = cx.ast(def.ast);
        cx.low.c.r.s.attributes(def.krate as usize, ast, def.attrs, |k| {
            found |= ast.tokens.kind[k] == IDENT && cx.text(def.ast, k as u32) == "automatically_derived";
        });
    }
    found
}

fn visibility(cx: &mut Cx, a: u32, x: u32, open: u32) {
    let (first, second) = (cx.text_or(a, open + 1), cx.text_or(a, open + 2));
    let long = first == "in";
    let to = if long { second } else { first };
    // A longer path says more than the shorthand can.
    let alone = cx.ast(a).tokens.kind.get(open as usize + if long { 3 } else { 2 }) == Some(&b')');
    if !alone || !matches!(to, "self" | "super" | "crate") {
        return;
    }
    let at = (a, x);
    if to == "self" {
        let text = format!("unnecessary `pub({}self)`", if long { "in " } else { "" });
        cx.emit(&SELF_PUB, at, text, vec![(NOWHERE, "help: remove it".into())]);
    }
    if long {
        cx.emit(&WITHOUT, at, "usage of `pub` with `in`", vec![(NOWHERE, "help: remove it".into())]);
    } else {
        cx.emit(&WITH, at, "usage of `pub` without `in`", vec![(NOWHERE, "help: add it".into())]);
    }
}

fn mixed(cx: &mut Cx, a: u32, x: u32) {
    let ast = cx.ast(a);
    let body = ast.list(ast.nodes[x as usize].a).get(2).copied().unwrap_or(0);
    if body == 0 {
        return;
    }
    let mut first = None;
    for &f in ast.list(ast.nodes[body as usize].a) {
        let Some(f) = cx.low.c.r.strip(a, f) else { continue };
        let n = ast.nodes[f as usize];
        if n.kind != K::Field {
            return;
        }
        let public = n.a != 0 && ast.nodes[n.a as usize].a == 0;
        match first {
            None => first = Some(public),
            Some(all) if all != public => {
                let help = if all { "help: consider using public field here" } else { "help: consider using private field here" };
                let at = if n.a != 0 { n.a } else { f };
                cx.emit(&MIXED, (a, at), "mixed usage of pub and non-pub fields", vec![(NOWHERE, help.into())]);
                return;
            }
            _ => {}
        }
    }
}

fn fields(cx: &mut Cx, a: u32, x: u32) {
    let ast = cx.ast(a);
    let n = ast.nodes[x as usize];
    let list = ast.list(n.b);
    let is_wild = |f: u32| {
        let f = ast.nodes[f as usize];
        f.kind == K::FieldPat && f.a != 0 && ast.nodes[f.a as usize].kind == K::Wild
    };
    let all: Vec<u32> = list.iter().copied().filter(|&f| ast.nodes[f as usize].kind == K::FieldPat).collect();
    let wild: Vec<u32> = all.iter().copied().filter(|&f| is_wild(f)).collect();
    if !all.is_empty() && wild.len() == all.len() {
        let text = "all the struct fields are matched to a wildcard pattern, consider using `..`";
        let shown = exprs::start(cx, a, x);
        cx.emit_shown(&FIELD_WILD, (a, x), shown, text, vec![(NOWHERE, "help: try with `{ .. }` instead".into())]);
        return;
    }
    for f in wild {
        cx.emit(&FIELD_WILD, (a, f), "you matched a field with a wildcard pattern, consider using `..` instead", vec![]);
    }
}

/// A `;` after a block that ends in a value of no type, or before the end of one.
fn semicolons(cx: &mut Cx, a: u32, x: u32) {
    let ast = cx.ast(a);
    let list = ast.list(ast.nodes[x as usize].a);
    for (k, &written) in list.iter().enumerate() {
        // Not where an attribute is on the statement.
        if ast.nodes[written as usize].kind == K::With {
            continue;
        }
        let s = written;
        let n = ast.nodes[s as usize];
        // `{ .. };`
        let (semi, block) = if n.kind == K::Semi { (true, n.a) } else { (false, s) };
        let b = ast.nodes[block as usize];
        if b.kind != K::Block || b.a == 0 || b.b != 0 && cx.text_or(a, b.b) != "unsafe" {
            continue;
        }
        let Some(&last) = ast.list(b.a).last() else { continue };
        let ends = ast.nodes[crate::attrs::unwrap(ast, last) as usize].kind;
        if semi && !matches!(ends, K::Semi | K::Let) {
            cx.emit(&INSIDE, (a, s), "consider moving the `;` inside the block for consistent formatting", vec![(NOWHERE, "help: put the `;` here".into())]);
        } else if !semi && ends == K::Semi && k + 1 < list.len() {
            let shown = exprs::start(cx, a, block);
            cx.emit_shown(&OUTSIDE, (a, block), shown, "consider moving the `;` outside the block for consistent formatting", vec![(NOWHERE, "help: put the `;` here".into())]);
        }
    }
}
