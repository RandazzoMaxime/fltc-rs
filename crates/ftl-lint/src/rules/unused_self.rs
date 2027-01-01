//! Methods that take `self` and do not use it, and `else` after a branch that does not come back.

use ftl_syntax::Kind as K;
use ftl_syntax::lex::{IDENT, kw};
use ftl_types::tree::Tree;
use ftl_types::ty::Kind;

use crate::exports::Exports;
use crate::{Cx, Fact, Group, Lint, NOWHERE, Pass, Rule, attrs, exprs, lint, syntax};

static SELF: Lint = lint("clippy::unused_self", Group::Pedantic);
static ELSE: Lint = lint("clippy::redundant_else", Group::Pedantic);

pub static RULES: &[Rule] = &[Rule { lints: &[&SELF], pass: Pass::Finish(unused_self) }, Rule { lints: &[&ELSE], pass: Pass::Body(redundant_else) }];

fn unused_self(cx: &mut Cx, facts: &[Fact]) {
    let mut exports = Exports::new(cx, facts).as_library();
    let defs: Vec<u32> = cx.defs().collect();
    let root = cx.low.c.r.roots[cx.krate() as usize];
    for d in defs {
        let def = cx.def(d);
        let parent = cx.def(def.parent);
        if def.kind != K::Fn || parent.kind != K::Impl || cx.parts(def.parent)[1] != 0 {
            continue;
        }
        if cx.from_macro(def.ast) || cx.derived(def.ast) {
            continue;
        }
        let ast = cx.ast(def.ast);
        let parts = cx.parts(d);
        let (params, body) = (parts[2], parts[4]);
        if params == 0 || body == 0 {
            continue;
        }
        let Some(&this) = ast.list(params).iter().find(|&&p| ast.nodes[p as usize].kind == K::SelfParam) else { continue };
        if cx.settings.avoid_breaking_exported_api && exports.has(cx, d) {
            continue;
        }
        let block = ast.nodes[body as usize];
        let t = &ast.tokens;
        let open = block.tok as usize;
        if t.kind[open] != b'{' {
            continue;
        }
        let used = (open..t.data[open] as usize).any(|k| t.kind[k] == IDENT && t.data[k] == kw::self_);
        // A method that is yet to be written is to use it.
        let stub = block.a != 0
            && ast.list(block.a).last().is_some_and(|&last| {
                let mut last = attrs::unwrap(ast, last);
                if ast.nodes[last as usize].kind == K::Semi {
                    last = ast.nodes[last as usize].a;
                }
                ast.nodes[last as usize].kind == K::MacroCall && {
                    let text = syntax::snippet(cx.low.c.r.s, def.ast, last);
                    text.contains("todo") || text.contains("unimplemented")
                }
            });
        if !used && !stub {
            cx.d = d;
            let help = vec![(NOWHERE, "help: consider refactoring to an associated function".to_string())];
            // From `&`, a lifetime or `mut`.
            let mut tok = ast.nodes[this as usize].tok;
            while tok > 0 && (matches!(t.kind[tok as usize - 1], b'&' | ftl_syntax::lex::LIFETIME) || cx.text_or(def.ast, tok - 1) == "mut") {
                tok -= 1;
            }
            let shown = (u32::MAX, cx.low.c.r.s.token_at(def.ast, tok));
            cx.emit_shown(&SELF, (def.ast, this), shown, "unused `self` argument", help);
        }
    }
    cx.d = root;
}

/// Whether an expression does not come back: by what it is, or by its type.
fn never(cx: &Cx, tree: &Tree, written: &std::collections::HashMap<(u32, u32), ftl_types::tree::Id>, a: u32, x: u32) -> bool {
    let ast = cx.ast(a);
    let mut x = attrs::unwrap(ast, x);
    if ast.nodes[x as usize].kind == K::Semi {
        x = ast.nodes[x as usize].a;
    }
    let n = ast.nodes[x as usize];
    match n.kind {
        K::Return | K::Break | K::Continue | K::Become => true,
        K::Block if n.a != 0 && written.get(&(a, x)).is_none_or(|&e| !matches!(cx.kind(tree.exprs[e as usize].ty), Kind::Never)) => {
            // A labelled block can be left.
            n.b == 0 && ast.list(n.a).last().is_some_and(|&last| never(cx, tree, written, a, last))
        }
        K::If => {
            let parts = ast.list(n.a);
            parts.get(2).is_some_and(|&other| other != 0 && never(cx, tree, written, a, parts[1]) && never(cx, tree, written, a, other))
        }
        _ => written.get(&(a, x)).is_some_and(|&e| matches!(cx.kind(tree.exprs[e as usize].ty), Kind::Never)),
    }
}

fn redundant_else(cx: &mut Cx, tree: &Tree) {
    if cx.derived(cx.def(cx.d).ast) {
        return;
    }
    let written = exprs::written(tree);
    for (a, x) in exprs::own_nodes(cx) {
        let ast = cx.ast(a);
        let n = ast.nodes[x as usize];
        if n.kind != K::Block || n.a == 0 {
            continue;
        }
        for &statement in ast.list(n.a) {
            let Some(statement) = cx.low.c.r.strip(a, statement) else { continue };
            let mut next = attrs::unwrap(ast, statement);
            if ast.nodes[next as usize].kind == K::Semi {
                next = ast.nodes[next as usize].a;
            }
            let mut then = None;
            // Down the chain, as long as each branch does not come back.
            while ast.nodes[next as usize].kind == K::If {
                let parts = ast.list(ast.nodes[next as usize].a);
                let (branch, other) = (parts[1], parts.get(2).copied().unwrap_or(0));
                let never = never(cx, tree, &written, a, branch);
                if other == 0 || !never {
                    then = None;
                    break;
                }
                then = Some(branch);
                next = other;
            }
            let Some(then) = then else { continue };
            if ast.nodes[next as usize].kind != K::Block {
                continue;
            }
            // From the end of the branch before the `else`.
            let t = &ast.tokens;
            let open = ast.nodes[then as usize].tok as usize;
            if t.kind[open] != b'{' {
                continue;
            }
            let close = cx.low.c.r.s.token_at(a, t.data[open]);
            let help = vec![(NOWHERE, "help: remove the `else` block and move the contents out".to_string())];
            cx.emit_shown(&ELSE, (a, statement), (u32::MAX, close + 1), "redundant else block", help);
        }
    }
}
