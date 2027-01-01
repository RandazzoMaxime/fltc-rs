//! Documentation of what other crates do not see, and `#[must_use]` on methods that return `Self`.

use ftl_syntax::Kind as K;
use ftl_syntax::lex::{DOC, IDENT};

use super::docs::{documented, hidden};
use crate::exports::Exports;
use crate::{Cx, Fact, Group, Lint, NOWHERE, Pass, Rule, lint, syntax};

static DOCS: Lint = lint("clippy::missing_docs_in_private_items", Group::Restriction);
static SELF: Lint = lint("clippy::return_self_not_must_use", Group::Pedantic);

pub static RULES: &[Rule] = &[Rule { lints: &[&DOCS], pass: Pass::Finish(private_docs) }, Rule { lints: &[&SELF], pass: Pass::Finish(returns_self) }];

fn private_docs(cx: &mut Cx, facts: &[Fact]) {
    if cx.low.c.r.s.crates[cx.krate() as usize].unit.test {
        return;
    }
    let mut exports = Exports::new(cx, facts).as_library();
    let defs: Vec<u32> = cx.defs().collect();
    let root = cx.low.c.r.roots[cx.krate() as usize];
    for d in defs {
        let def = cx.def(d);
        if d == root || def.node == 0 || cx.from_macro(def.ast) || cx.derived(def.ast) {
            continue;
        }
        let parent = cx.def(def.parent);
        let mut up = cx.parent(d);
        while up != 0 && !matches!(cx.def(up).kind, K::Fn | K::Const | K::Static | K::TypeAlias | K::File) {
            up = cx.parent(up);
        }
        // Nothing that is in a body is looked at.
        if parent.kind == K::Impl && cx.parts(def.parent)[1] != 0 || matches!(cx.def(up).kind, K::Fn | K::Const | K::Static | K::TypeAlias) {
            continue;
        }
        // What an `extern` block declares is not looked at.
        if def.kind == K::Fn && parent.kind != K::Trait && cx.parts(d)[4] == 0 {
            continue;
        }
        let what = match def.kind {
            K::Fn if parent.kind == K::Impl || parent.kind == K::Trait => {
                let params = cx.parts(d)[2];
                let ast = cx.ast(def.ast);
                let method = params != 0 && ast.list(params).iter().any(|&p| ast.nodes[p as usize].kind == K::SelfParam);
                if method { "a method" } else { "an associated function" }
            }
            K::Fn if def.parent == root && cx.name(d) == "main" => continue,
            K::Fn => "a function",
            K::Struct => "a struct",
            K::Union => "a union",
            K::Enum => "an enum",
            // Clippy takes `A = 1` for what a macro wrote: it does not end as it begins.
            K::Variant if cx.ast(def.ast).nodes[def.node as usize].a == 0 && cx.ast(def.ast).nodes[def.node as usize].b != 0 => continue,
            K::Variant => "a variant",
            K::Trait => "a trait",
            K::TypeAlias => "a type alias",
            K::Const if parent.kind == K::Impl || parent.kind == K::Trait => "an associated constant",
            K::Const if cx.name(d) == "_" => continue,
            K::Const => "a constant",
            K::Static => "a static",
            K::Mod => "a module",
            K::MacroDef if def.attrs != 0 => continue,
            K::MacroDef => "a macro",
            _ => continue,
        };
        cx.d = d;
        // What is exported is for `missing_docs`.
        let exported = exports.has(cx, d);
        if hidden(cx, d) {
            continue;
        }
        let in_file = def.kind == K::Mod
            && cx.low.c.r.s.inside.get(&(def.ast, def.node)).is_some_and(|&f| {
                let ast = cx.ast(f);
                let n = ast.nodes[ast.root as usize];
                n.kind == K::With && ast.list(n.a).iter().any(|&x| ast.tokens.kind[ast.nodes[x as usize].tok as usize] == DOC)
            });
        if !exported && !in_file && !documented(cx, def.ast, def.node) {
            let tok = cx.ast(def.ast).nodes[def.node as usize].tok;
            let at = (u32::MAX, cx.low.c.r.s.token_at(def.ast, tok));
            cx.emit_shown(&DOCS, (def.ast, def.node), at, format!("missing documentation for {what}"), vec![]);
        }
        // The fields, which are no definitions of their own.
        if matches!(def.kind, K::Struct | K::Union | K::Variant) {
            let ast = cx.ast(def.ast);
            let body = if def.kind == K::Variant { ast.nodes[def.node as usize].a } else { cx.parts(d)[2] };
            if body == 0 || ast.nodes[body as usize].kind != K::Fields {
                continue;
            }
            for &f in ast.list(ast.nodes[body as usize].a) {
                let Some(node) = cx.low.c.r.strip(def.ast, f) else { continue };
                let n = ast.nodes[node as usize];
                let public = n.a != 0 && ast.nodes[n.a as usize].a == 0;
                // The fields of a variant are as visible as their enum.
                let seen = if def.kind == K::Variant { exports.has(cx, def.parent) } else { exported && public };
                if !seen && !cx.text(def.ast, n.tok).starts_with("__") && !documented(cx, def.ast, node) {
                    let at = (u32::MAX, cx.low.c.r.s.token_at(def.ast, n.tok));
                    cx.emit_shown(&DOCS, (def.ast, node), at, "missing documentation for a field", vec![]);
                }
            }
        }
    }
    cx.d = root;
}

fn returns_self(cx: &mut Cx, facts: &[Fact]) {
    let mut exports = Exports::new(cx, facts).as_library();
    let defs: Vec<u32> = cx.defs().collect();
    let root = cx.low.c.r.roots[cx.krate() as usize];
    for d in defs {
        let def = cx.def(d);
        let parent = cx.def(def.parent);
        let of_impl = parent.kind == K::Impl && cx.parts(def.parent)[1] == 0;
        if def.kind != K::Fn || !of_impl && parent.kind != K::Trait || cx.from_macro(def.ast) || cx.derived(def.ast) {
            continue;
        }
        let parts = cx.parts(d);
        let (params, ret) = (parts[2], parts[3]);
        let ast = cx.ast(def.ast);
        if params == 0 || ret == 0 || !ast.list(params).iter().any(|&p| ast.nodes[p as usize].kind == K::SelfParam) {
            continue;
        }
        let session = cx.low.c.r.s;
        let written = syntax::snippet(session, def.ast, ret);
        let own = written == "Self" || of_impl && written == syntax::snippet(session, parent.ast, cx.parts(def.parent)[2]);
        cx.d = d;
        if !own || !Exports::is_public(cx, d) || !exports.has(cx, d) {
            continue;
        }
        let must_use = |cx: &Cx, d: u32| {
            let def = cx.def(d);
            let ast = cx.ast(def.ast);
            let mut found = false;
            if def.attrs != 0 {
                cx.low.c.r.s.attributes(def.krate as usize, ast, def.attrs, |k| {
                    found |= ast.tokens.kind[k] == IDENT && cx.text(def.ast, k as u32) == "must_use";
                });
            }
            found
        };
        let type_must = of_impl && {
            let this = cx.low.c.implementation(def.parent).this;
            matches!(cx.kind(this), ftl_types::ty::Kind::Adt(t, _) if must_use(cx, t))
        };
        if must_use(cx, d) || type_must {
            continue;
        }
        let v = Exports::visibility(cx, d);
        let start = if v != 0 { (def.ast, v) } else { crate::exprs::start(cx, def.ast, def.node) };
        let help = vec![(NOWHERE, "help: consider adding the `#[must_use]` attribute to the method or directly to the `Self` type".to_string())];
        cx.emit_shown(&SELF, (def.ast, def.node), start, "missing `#[must_use]` attribute on a method returning `Self`", help);
    }
    cx.d = root;
}
