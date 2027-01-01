//! rustc's own lints on `unsafe`.

use std::collections::HashSet;

use ftl_syntax::Kind as K;
use ftl_syntax::parse::qual;
use ftl_types::tree::Tree;

use super::unsafe_ops::{ops_of, places};
use crate::{Cx, Group, Level, Lint, Pass, Rule, exprs, lint, syntax};

static CODE: Lint = Lint { name: "unsafe_code", group: Group::Rustc, level: Level::Allow };
static OP: Lint = lint("unsafe_op_in_unsafe_fn", Group::Rustc);

pub static RULES: &[Rule] = &[Rule { lints: &[&CODE], pass: Pass::Item(code) }, Rule { lints: &[&OP], pass: Pass::Body(op) }];

fn code(cx: &mut Cx) {
    let def = cx.def(cx.d);
    if def.node != 0 && !cx.from_macro(def.ast) {
        let parts = cx.parts(cx.d);
        let of = cx.def(def.parent).kind;
        let foreign = cx.low.c.r.extern_blocks.iter().any(|b| (b.0..b.1).contains(&cx.d));
        let text = match def.kind {
            K::Fn if parts[5] & qual::UNSAFE == 0 || foreign => None,
            K::Fn if !matches!(of, K::Impl | K::Trait) => Some("declaration of an `unsafe` function"),
            K::Fn if parts[4] == 0 => Some("declaration of an `unsafe` method"),
            K::Fn => Some("implementation of an `unsafe` method"),
            K::Impl if parts[4] & qual::UNSAFE != 0 => Some("implementation of an `unsafe` trait"),
            K::Trait if parts[4] & qual::UNSAFE != 0 => Some("declaration of an `unsafe` trait"),
            _ => None,
        };
        if let Some(text) = text {
            if def.kind == K::Fn {
                cx.emit(&CODE, (def.ast, def.node), text, vec![]);
            } else {
                // The node starts behind its first words.
                let ast = cx.ast(def.ast);
                let vis = if def.kind == K::Trait && parts[0] != 0 && ast.nodes[parts[0] as usize].kind == K::Vis { Some(ast.nodes[parts[0] as usize].tok) } else { None };
                let mut tok = ast.nodes[def.node as usize].tok;
                while tok > 0 && matches!(cx.text_or(def.ast, tok), "impl" | "trait" | "auto") {
                    tok -= 1;
                }
                let at = (u32::MAX, cx.low.c.r.s.token_at(def.ast, vis.unwrap_or(tok)));
                cx.emit_shown(&CODE, (def.ast, def.node), at, text, vec![]);
            }
        }
    }
    for (a, x) in exprs::own_nodes(cx) {
        let n = cx.ast(a).nodes[x as usize];
        if n.kind == K::Block && n.b != 0 && cx.text_or(a, n.b) == "unsafe" && cx.by_user((a, x)) {
            let at = (u32::MAX, cx.low.c.r.s.token_at(a, n.b));
            cx.emit_shown(&CODE, (a, x), at, "usage of an `unsafe` block", vec![]);
        }
    }
}

/// Warned of since the edition of 2024; who asks for it in an older one gets nothing.
fn op(cx: &mut Cx, tree: &Tree) {
    let def = cx.def(cx.d);
    let edition = cx.low.c.r.s.crates[cx.krate() as usize].unit.edition;
    if edition < 2024 || def.kind != K::Fn || cx.from_macro(def.ast) || tree.spans.len() != tree.exprs.len() {
        return;
    }
    let parts = cx.parts(cx.d);
    if parts[5] & qual::UNSAFE == 0 || parts[4] == 0 {
        return;
    }
    let (ops, derefs) = ops_of(cx, tree);
    let (a, ast) = (def.ast, cx.ast(def.ast));
    let (mut free, mut found) = (HashSet::new(), vec![]);
    syntax::walk(ast, parts[4], &mut |y| {
        let n = ast.nodes[y as usize];
        if n.kind == K::Block && n.b != 0 && cx.text_or(a, n.b) == "unsafe" {
            return false;
        }
        match n.kind {
            K::RawConst | K::RawMut => places(ast, a, n.a, &derefs, &mut free),
            K::Assign if ast.nodes[n.a as usize].kind == K::FieldOf => places(ast, a, n.a, &derefs, &mut free),
            _ => {}
        }
        if let Some(&what) = ops.get(&(a, y))
            && !free.contains(&y)
        {
            found.push((y, what));
        }
        true
    });
    for (y, what) in found {
        let what = match what.split(' ').next() {
            Some("raw") => "dereference of raw pointer".into(),
            Some("union") => "access to union field".into(),
            Some("inline") => "use of inline assembly".into(),
            Some("unsafe") => "call to unsafe function".into(),
            _ => String::from("use of mutable static"),
        };
        cx.emit(&OP, (a, y), format!("{what} is unsafe and requires unsafe block"), vec![]);
    }
}
