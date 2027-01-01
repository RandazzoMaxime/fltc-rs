//! `private_interfaces`: a type that is not `pub` in what other crates see.

use ftl_resolve::To;
use ftl_syntax::Kind as K;
use ftl_syntax::ast::Id;

use super::must_use::path;
use crate::exports::Exports;
use crate::{Cx, Fact, Group, Lint, Pass, Rule, lint, syntax};

static PRIVATE_INTERFACES: Lint = lint("private_interfaces", Group::Rustc);

pub static RULES: &[Rule] = &[Rule { lints: &[&PRIVATE_INTERFACES], pass: Pass::Finish(private) }];

/// Whether an item is written with `pub` without a restriction.
fn plain_pub(cx: &Cx, d: u32) -> bool {
    let v = Exports::visibility(cx, d);
    v != 0 && cx.ast(cx.def(d).ast).nodes[v as usize].a == 0
}

/// The types in what is written at `x` that are less public than a `pub` item.
fn hidden(cx: &Cx, a: u32, x: Id, out: &mut Vec<u32>) {
    if x == 0 {
        return;
    }
    let ast = cx.ast(a);
    syntax::walk(ast, x, &mut |x| {
        if ast.nodes[x as usize].kind == K::Path {
            let res = cx.low.c.r.at(a, x);
            if res.rest() == 0
                && let To::Def(t) = res.to()
                && matches!(cx.def(t).kind, K::Struct | K::Enum | K::Union)
                && cx.def(t).krate == cx.krate()
                && !cx.from_macro(cx.def(t).ast)
                && !plain_pub(cx, t)
                && !out.contains(&t)
            {
                out.push(t);
            }
        }
        true
    });
}

/// `at` is the first and the last node of what is reported.
fn report(cx: &mut Cx, d: u32, node: Id, item: &str, types: Vec<u32>) {
    let a = cx.def(d).ast;
    for t in types {
        let text = format!("type `{}` is more private than the item `{item}`", path(cx, t));
        cx.emit_in(d, &PRIVATE_INTERFACES, (a, node), text, vec![]);
    }
}

fn private(cx: &mut Cx, facts: &[Fact]) {
    let mut exports = Exports::new(cx, facts);
    if exports.program() {
        return;
    }
    for d in cx.defs().collect::<Vec<_>>() {
        let def = cx.def(d);
        let parent = cx.def(def.parent);
        if def.node == 0 || cx.from_macro(def.ast) || parent.kind == K::Impl && cx.parts(def.parent)[1] != 0 {
            continue;
        }
        let a = def.ast;
        let ast = cx.ast(a);
        match def.kind {
            K::Fn if exports.has(cx, d) => {
                let parts = cx.parts(d);
                let mut types = vec![];
                for &p in if parts[2] == 0 { &[] } else { ast.list(parts[2]) } {
                    if ast.nodes[p as usize].kind == K::Param {
                        hidden(cx, a, ast.nodes[p as usize].b, &mut types);
                    }
                }
                hidden(cx, a, parts[3], &mut types);
                let item = path(cx, d);
                let node = if parts[0] != 0 { parts[0] } else { def.node };
                report(cx, d, node, &item, types);
            }
            K::TypeAlias if exports.has(cx, d) && parent.kind == K::Mod || parent.kind == K::File && def.kind == K::TypeAlias && exports.has(cx, d) => {
                let parts = cx.parts(d);
                let mut types = vec![];
                hidden(cx, a, parts[3], &mut types);
                let item = path(cx, d);
                report(cx, d, parts[0], &item, types);
            }
            K::Struct | K::Union if exports.has(cx, d) => {
                let mut fields = vec![];
                syntax::walk(ast, def.node, &mut |x| {
                    if ast.nodes[x as usize].kind == K::Fields || ast.nodes[x as usize].kind == K::Tuple && x == cx.parts(d)[2] {
                        fields.extend(ast.list(ast.nodes[x as usize].a).iter().copied());
                        return false;
                    }
                    true
                });
                for (k, f) in fields.into_iter().enumerate() {
                    let Some(f) = cx.low.c.r.strip(a, f) else { continue };
                    let n = ast.nodes[f as usize];
                    if n.kind != K::Field || n.a == 0 || ast.nodes[n.a as usize].a != 0 {
                        continue;
                    }
                    let mut types = vec![];
                    hidden(cx, a, n.b, &mut types);
                    let name = if ast.tokens.kind[n.tok as usize] == ftl_syntax::lex::IDENT && n.tok != ast.nodes[n.b as usize].tok { cx.text(a, n.tok).to_string() } else { k.to_string() };
                    let item = format!("{}::{name}", path(cx, d));
                    report(cx, d, n.a, &item, types);
                }
            }
            K::Variant if exports.has(cx, d) => {
                let body = ast.nodes[def.node as usize].a;
                if body == 0 {
                    continue;
                }
                let tuple = ast.nodes[body as usize].kind == K::Tuple;
                for (k, &f) in ast.list(ast.nodes[body as usize].a).iter().enumerate() {
                    let Some(f) = cx.low.c.r.strip(a, f) else { continue };
                    let n = ast.nodes[f as usize];
                    let mut types = vec![];
                    hidden(cx, a, n.b, &mut types);
                    if !types.is_empty() {
                        let name = if tuple { k.to_string() } else { cx.text(a, n.tok).to_string() };
                        let item = format!("{}::{name}", path(cx, d));
                        report(cx, d, f, &item, types);
                    }
                }
            }
            _ => {}
        }
    }
}
