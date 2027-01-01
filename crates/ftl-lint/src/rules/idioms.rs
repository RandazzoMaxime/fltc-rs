//! `;` after an `if` or a `match`, `if !x {..} else {..}`, `if .. { panic!() }` and raw strings.

use ftl_syntax::Kind as K;
use ftl_syntax::lex::TEXT;
use ftl_types::tree::Tree;
use ftl_types::ty::Kind;

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, attrs, exprs, lint, macros};

static SEMI: Lint = lint("clippy::unnecessary_semicolon", Group::Pedantic);
static NOT_ELSE: Lint = lint("clippy::if_not_else", Group::Pedantic);
static ASSERT: Lint = lint("clippy::manual_assert", Group::Pedantic);
static RAW: Lint = lint("clippy::needless_raw_strings", Group::Restriction);
static HASHES: Lint = lint("clippy::needless_raw_string_hashes", Group::Pedantic);

pub static RULES: &[Rule] = &[
    Rule { lints: &[&SEMI, &NOT_ELSE], pass: Pass::Body(branches) },
    Rule { lints: &[&ASSERT, &RAW, &HASHES], pass: Pass::Body(panics_and_strings) },
];

fn branches(cx: &mut Cx, tree: &Tree) {
    if cx.derived(cx.def(cx.d).ast) {
        return;
    }
    let written = exprs::written(tree);
    let unit = |cx: &Cx, a: u32, x: u32| {
        written.get(&(a, x)).is_some_and(|&e| matches!(cx.kind(tree.exprs[e as usize].ty), Kind::Tuple(l) if cx.low.c.t.get(l).is_empty()))
    };
    let edition = cx.low.c.r.s.crates[cx.krate() as usize].unit.edition;
    let nodes = exprs::own_nodes(cx);
    // What stands behind an `else` is one with what is before it.
    let chained: std::collections::HashSet<(u32, u32)> = nodes
        .iter()
        .filter_map(|&(a, x)| {
            let ast = cx.ast(a);
            let n = ast.nodes[x as usize];
            (n.kind == K::If).then(|| ast.list(n.a).get(2).map(|&e| (a, e)))?
        })
        .collect();
    for (a, x) in nodes {
        let ast = cx.ast(a);
        let n = ast.nodes[x as usize];
        match n.kind {
            K::If if !chained.contains(&(a, x)) => {
                let parts = ast.list(n.a);
                let (cond, other) = (parts[0], parts.get(2).copied().unwrap_or(0));
                if other == 0 || ast.nodes[other as usize].kind != K::Block {
                    continue;
                }
                let c = ast.nodes[cond as usize];
                let text = match c.kind {
                    K::Not => "unnecessary boolean `not` operation",
                    K::Ne if crate::syntax::snippet(cx.low.c.r.s, a, c.b) != "0" => "unnecessary `!=` operation",
                    _ => continue,
                };
                cx.emit(&NOT_ELSE, (a, x), text, vec![(NOWHERE, "help: swap the blocks of the `if`/`else`".into())]);
            }
            K::Block if n.a != 0 => {
                let list = ast.list(n.a);
                for (k, &s) in list.iter().enumerate() {
                    let node = ast.nodes[s as usize];
                    if node.kind != K::Semi {
                        continue;
                    }
                    let inner = ast.nodes[node.a as usize];
                    if !matches!(inner.kind, K::If | K::Match) || !unit(cx, a, node.a) {
                        continue;
                    }
                    // The last one gives the block its type, and before 2024 keeps temporaries longer.
                    if k + 1 == list.len() && (edition <= 2021 || !unit(cx, a, x)) {
                        continue;
                    }
                    let mut last = 0;
                    crate::syntax::walk(ast, node.a, &mut |y| {
                        last = last.max(ast.nodes[y as usize].tok);
                        true
                    });
                    let session = cx.low.c.r.s;
                    let mut semi = last;
                    while ast.tokens.kind.get(semi as usize).is_some_and(|&t| t != b';') {
                        if matches!(ast.tokens.kind[semi as usize], b'{' | b'(' | b'[') {
                            semi = ast.tokens.data[semi as usize];
                        }
                        semi += 1;
                    }
                    if ast.tokens.kind.get(semi as usize) != Some(&b';') {
                        continue;
                    }
                    let at = session.token_at(a, semi);
                    let before = session.text[..at as usize].trim_end().len() as u32;
                    let help = vec![(NOWHERE, "help: remove".to_string())];
                    cx.emit_shown(&SEMI, (a, s), (u32::MAX, before), "unnecessary semicolon", help);
                }
            }
            _ => {}
        }
    }
}

fn panics_and_strings(cx: &mut Cx, tree: &Tree) {
    if cx.derived(cx.def(cx.d).ast) {
        return;
    }
    let calls = macros::calls(cx, tree);
    let mut else_parts = std::collections::HashSet::new();
    for (a, x) in exprs::own_nodes(cx) {
        let ast = cx.ast(a);
        let n = ast.nodes[x as usize];
        match n.kind {
            K::If => {
                let parts = ast.list(n.a);
                let (cond, then, other) = (parts[0], parts[1], parts.get(2).copied().unwrap_or(0));
                if other != 0 {
                    else_parts.insert((a, other));
                    continue;
                }
                let block = ast.nodes[then as usize];
                if else_parts.contains(&(a, x)) || ast.nodes[cond as usize].kind == K::LetCond || block.a == 0 || ast.list(block.a).len() != 1 {
                    continue;
                }
                let mut only = attrs::unwrap(ast, ast.list(block.a)[0]);
                if ast.nodes[only as usize].kind == K::Semi {
                    only = ast.nodes[only as usize].a;
                }
                let panics = calls.iter().any(|c| c.std("panic") && c.at == (a, only) && !macros::arguments(cx, c).is_empty());
                if panics && !crate::syntax::snippet(cx.low.c.r.s, a, cond).contains('\n') {
                    let help = vec![(NOWHERE, "help: replace `if`-then-`panic!` with `assert!`".to_string())];
                    cx.emit(&ASSERT, (a, x), "only a `panic!` in `if`-then statement", help);
                }
            }
            K::Literal if ast.tokens.kind[n.tok as usize] == TEXT => raw(cx, a, x, n.tok),
            _ => {}
        }
    }
    // The strings in the arguments of macros, format strings among them.
    for call in &calls {
        for (from, to) in macros::arguments(cx, call) {
            let ast = cx.ast(call.at.0);
            if to == from + 1 && ast.tokens.kind[from as usize] == TEXT {
                raw(cx, call.at.0, call.at.1, from);
            }
        }
    }
}

fn raw(cx: &mut Cx, a: u32, x: u32, tok: u32) {
    let text = cx.low.c.r.s.token_text(a, tok);
    let prefix = if text.starts_with("br") || text.starts_with("cr") { 2 } else { 1 };
    if !text.starts_with('r') && prefix != 2 {
        return;
    }
    let hashes = text[prefix..].bytes().take_while(|&b| b == b'#').count();
    let Some(inner) = text.get(prefix + hashes + 1..text.len().saturating_sub(hashes + 1)) else { return };
    let at = (u32::MAX, cx.low.c.r.s.token_at(a, tok));
    if !inner.contains(['\\', '"']) && cx.wants(&RAW, (a, x)) {
        cx.emit_shown(&RAW, (a, x), at, "unnecessary raw string literal", vec![(NOWHERE, "help: use a plain literal instead".into())]);
        return;
    }
    // A quote is closed by as many `#` as there are, or more.
    let needed = inner.split('"').skip(1).map(|after| 1 + after.bytes().take_while(|&b| b == b'#').count()).max().unwrap_or(0);
    if hashes > needed {
        cx.emit_shown(&HASHES, (a, x), at, "unnecessary hashes around raw string literal", vec![(NOWHERE, "help: remove the extra hashes".into())]);
    }
}
