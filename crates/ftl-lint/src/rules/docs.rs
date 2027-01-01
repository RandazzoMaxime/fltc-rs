//! `missing_docs`: what other crates see and nothing is written about.

use ftl_syntax::lex::DOC;
use ftl_syntax::ast::Id;
use ftl_syntax::Kind as K;

use crate::exports::Exports;
use crate::{Cx, Fact, Group, Level, Lint, Pass, Rule, around, syntax};

static MISSING_DOCS: Lint = Lint { name: "missing_docs", group: Group::Rustc, level: Level::Allow };

pub static RULES: &[Rule] = &[
    Rule { lints: &[], pass: Pass::Item(turned_on) },
    Rule { lints: &[&MISSING_DOCS], pass: Pass::Finish(missing_docs) },
];

/// Few crates ask for this lint: only those that do are looked through.
fn turned_on(cx: &mut Cx) {
    let def = cx.def(cx.d);
    let lists = around(cx, def.ast, def.node);
    let mut trees = vec![];
    if def.kind == K::File {
        trees.push((def.ast, cx.ast(def.ast).root));
    } else if def.kind == K::Mod
        && let Some(&file) = cx.low.c.r.s.inside.get(&(def.ast, def.node))
    {
        trees.push((file, cx.ast(file).root));
    }
    let mut all: Vec<(u32, u32)> = lists.into_iter().map(|l| (def.ast, l)).collect();
    for (a, root) in trees {
        let n = cx.ast(a).nodes[root as usize];
        if n.kind == K::With {
            all.push((a, n.a));
        }
    }
    let krate = cx.krate();
    let on = all.into_iter().any(|(a, l)| {
        crate::levels::attributes(cx.low, krate, a, l).iter().any(|s| s.1.name == MISSING_DOCS.name && s.1.level != Level::Allow)
    });
    if on {
        cx.fact("wants missing_docs".into());
    }
}

pub fn documented(cx: &Cx, a: u32, node: Id) -> bool {
    let ast = cx.ast(a);
    around(cx, a, node).into_iter().any(|list| {
        ast.list(list).iter().any(|&x| {
            let tok = ast.nodes[x as usize].tok;
            ast.tokens.kind[tok as usize] == DOC || cx.text_or(a, tok + 1) == "doc"
        })
    })
}

/// `#[doc(hidden)]`, on it, on what it is in or on the type that an `impl` is for, asks for no documentation.
pub fn hidden(cx: &mut Cx, mut d: u32) -> bool {
    while d != 0 && cx.def(d).krate == cx.krate() {
        let def = cx.def(d);
        let ast = cx.ast(def.ast);
        if around(cx, def.ast, def.node).into_iter().any(|list| {
            ast.list(list).iter().any(|&x| {
                let tok = ast.nodes[x as usize].tok;
                cx.text_or(def.ast, tok + 1) == "doc" && cx.text_or(def.ast, tok + 3) == "hidden"
            })
        }) {
            return true;
        }
        let parent = cx.def(d).parent;
        if cx.def(parent).kind == K::Impl {
            let this = cx.low.c.implementation(parent).this;
            if let ftl_types::ty::Kind::Adt(t, _) = cx.kind(cx.peel(this))
                && cx.def(t).krate == cx.krate()
                && hidden(cx, t)
            {
                return true;
            }
        }
        d = cx.parent(d);
    }
    false
}

fn missing_docs(cx: &mut Cx, facts: &[Fact]) {
    if !facts.iter().any(|f| f.text == "wants missing_docs") && !cx.settings.flags.iter().any(|f| f.0 != Level::Allow && f.1 == "missing_docs") {
        return;
    }
    let mut exports = Exports::new(cx, facts);
    if exports.program() {
        return;
    }
    let defs: Vec<u32> = cx.defs().collect();
    let root = cx.low.c.r.roots[cx.krate() as usize];
    for d in defs {
        let def = cx.def(d);
        let parent = cx.def(def.parent);
        if d == root || def.node == 0 || cx.from_macro(def.ast) || parent.kind == K::Impl && cx.parts(def.parent)[1] != 0 {
            continue;
        }
        let (a, what) = match def.kind {
            K::Fn if parent.kind == K::Impl || parent.kind == K::Trait => {
                let params = cx.parts(d)[2];
                let ast = cx.ast(def.ast);
                let has_self = params != 0 && ast.list(params).iter().any(|&p| ast.nodes[p as usize].kind == K::SelfParam);
                ("a", if has_self { "method" } else { "associated function" })
            }
            K::Fn => ("a", "function"),
            K::Struct => ("a", "struct"),
            K::Union => ("a", "union"),
            K::Enum => ("an", "enum"),
            K::Variant => ("a", "variant"),
            K::Trait => ("a", "trait"),
            K::TypeAlias => ("a", "type alias"),
            K::Const if parent.kind == K::Impl || parent.kind == K::Trait => ("an", "associated constant"),
            K::Const => ("a", "constant"),
            K::Static => ("a", "static"),
            K::Mod => ("a", "module"),
            _ => continue,
        };
        if !exports.has(cx, d) || hidden(cx, d) {
            continue;
        }
        // A module may be documented in its file.
        let in_file = def.kind == K::Mod
            && cx.low.c.r.s.inside.get(&(def.ast, def.node)).is_some_and(|&f| {
                let n = cx.ast(f).nodes[cx.ast(f).root as usize];
                n.kind == K::With && {
                    let ast = cx.ast(f);
                    ast.list(n.a).iter().any(|&x| ast.tokens.kind[ast.nodes[x as usize].tok as usize] == DOC)
                }
            });
        if !in_file && !documented(cx, def.ast, def.node) {
            let v = Exports::visibility(cx, d);
            let at = (def.ast, if v != 0 { v } else { def.node });
            cx.emit_in(d, &MISSING_DOCS, at, format!("missing documentation for {a} {what}"), vec![]);
        }
        if def.kind == K::Struct {
            fields(cx, d);
        }
    }
}

fn fields(cx: &mut Cx, d: u32) {
    let def = cx.def(d);
    let ast = cx.ast(def.ast);
    let mut found = vec![];
    syntax::walk(ast, def.node, &mut |x| {
        let n = ast.nodes[x as usize];
        if n.kind == K::Fields {
            found.extend(ast.list(n.a).iter().copied());
        }
        true
    });
    for f in found {
        let Some(f) = cx.low.c.r.strip(def.ast, f) else { continue };
        let n = ast.nodes[f as usize];
        if n.kind == K::Field && n.a != 0 && ast.nodes[n.a as usize].a == 0 && !documented(cx, def.ast, f) {
            cx.emit_in(d, &MISSING_DOCS, (def.ast, n.a), "missing documentation for a struct field", vec![]);
        }
    }
}
