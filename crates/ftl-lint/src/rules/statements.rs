//! Lints of rustc that only need the syntax of a function: `while_true`, `unused_parens`, `unused_labels`
//! and `redundant_semicolons`.

use ftl_syntax::ast::Id;
use ftl_syntax::lex::{IDENT, LIFETIME, kw};
use ftl_syntax::{Ast, Kind as K};

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint, syntax};

static WHILE_TRUE: Lint = lint("while_true", Group::Rustc);
static UNUSED_PARENS: Lint = lint("unused_parens", Group::Rustc);
static UNUSED_LABELS: Lint = lint("unused_labels", Group::Rustc);
static REDUNDANT_SEMICOLONS: Lint = lint("redundant_semicolons", Group::Rustc);

pub static RULES: &[Rule] = &[Rule { lints: &[&WHILE_TRUE, &UNUSED_PARENS, &UNUSED_LABELS, &REDUNDANT_SEMICOLONS], pass: Pass::Item(statements) }];

/// The nodes of a function, constant or static that were written and not removed by `cfg`; items in it have
/// their own turn.
pub fn written(cx: &mut Cx) -> Vec<Id> {
    let def = cx.def(cx.d);
    let mut out = vec![];
    if !matches!(def.kind, K::Fn | K::Const | K::Static) || def.node == 0 || cx.from_macro(def.ast) {
        return out;
    }
    let ast = cx.ast(def.ast);
    syntax::walk(ast, def.node, &mut |x| {
        let n = ast.nodes[x as usize];
        if n.kind == K::With && cx.low.c.r.strip(def.ast, x).is_none() {
            return false;
        }
        if x != def.node && super::names::is_item(n.kind) {
            return false;
        }
        out.push(x);
        true
    });
    out
}

/// Whether a struct literal is in an expression, which parentheses may be there for.
fn has_struct(ast: &Ast, x: Id) -> bool {
    let mut found = false;
    syntax::walk(ast, x, &mut |x| {
        found |= ast.nodes[x as usize].kind == K::StructExpr;
        !found
    });
    found
}

fn parens(cx: &mut Cx, a: u32, x: Id, what: &str) {
    let ast = cx.ast(a);
    if x == 0 {
        return;
    }
    let n = ast.nodes[x as usize];
    if n.kind != K::Paren || ast.tokens.kind[n.tok as usize] != b'(' || n.a == 0 || ast.tokens.from(n.tok) != 0 {
        return;
    }
    let inner = ast.nodes[n.a as usize];
    // Parentheses around these say how to read them.
    // What begins with a block would be a statement by itself without them.
    let first = syntax::first_token(ast, n.a);
    let block = ast.tokens.kind[first as usize] == b'{' || matches!(cx.text_or(a, first), "unsafe" | "if" | "match" | "loop" | "while" | "for");
    if block && !matches!(inner.kind, K::Block | K::If | K::Match) || inner.kind == K::With || matches!(what, "`if` condition" | "`while` condition" | "`match` scrutinee expression") && has_struct(ast, n.a) {
        return;
    }
    let notes = vec![(NOWHERE, "help: remove these parentheses".into())];
    cx.emit_at(&UNUSED_PARENS, (a, x), n.tok, format!("unnecessary parentheses around {what}"), notes);
}

fn statements(cx: &mut Cx) {
    let a = cx.def(cx.d).ast;
    let nodes = written(cx);
    let ast = cx.ast(a);
    let t = &ast.tokens;
    let list = |at: u32| if at == 0 { &[][..] } else { ast.list(at) };
    for &x in &nodes {
        let n = ast.nodes[x as usize];
        if t.from(n.tok) != 0 {
            continue;
        }
        match n.kind {
            K::While => {
                let l = list(n.a);
                let mut c = ast.nodes[l[0] as usize];
                parens(cx, a, l[0], "`while` condition");
                while c.kind == K::Paren {
                    c = ast.nodes[c.a as usize];
                }
                if c.kind == K::Literal && t.kind[c.tok as usize] == IDENT && t.data[c.tok as usize] == kw::true_ {
                    let notes = vec![(NOWHERE, "help: use `loop`".into())];
                    cx.emit_at(&WHILE_TRUE, (a, x), n.tok, "denote infinite loops with `loop { ... }`", notes);
                }
                label(cx, a, x, n.tok, l[1]);
            }
            K::For => label(cx, a, x, n.tok, list(n.a)[2]),
            K::Loop => label(cx, a, x, n.tok, n.a),
            K::If => parens(cx, a, list(n.a)[0], "`if` condition"),
            K::Match => parens(cx, a, n.a, "`match` scrutinee expression"),
            K::Return => parens(cx, a, n.a, "`return` value"),
            // Before `else`, they may be needed.
            K::Let if list(n.a)[3] == 0 => parens(cx, a, list(n.a)[2], "assigned value"),
            K::Assign => parens(cx, a, n.b, "assigned value"),
            K::Call => list(n.b).iter().for_each(|&y| parens(cx, a, y, "function argument")),
            K::Method => {
                if let [_, args] = list(n.b)[..] {
                    list(args).iter().for_each(|&y| parens(cx, a, y, "method argument"));
                }
            }
            K::Block if t.kind[n.tok as usize] == b'{' => semicolons(cx, a, x, n.tok),
            _ => {}
        }
    }
}

/// A label before the keyword of a loop that nothing in the loop names.
fn label(cx: &mut Cx, a: u32, x: Id, keyword: u32, block: Id) {
    let ast = cx.ast(a);
    let t = &ast.tokens;
    let at = keyword as usize;
    if at < 2 || t.kind[at - 1] != b':' || t.kind[at - 2] != LIFETIME || block == 0 {
        return;
    }
    let name = t.data[at - 2];
    if cx.text(a, at as u32 - 2).trim_start_matches('\'').starts_with('_') {
        return;
    }
    let open = ast.nodes[block as usize].tok as usize;
    if t.kind[open] != b'{' || (open..t.data[open] as usize).any(|k| t.kind[k] == LIFETIME && t.data[k] == name) {
        return;
    }
    cx.emit_at(&UNUSED_LABELS, (a, x), at as u32 - 2, "unused label", vec![]);
}

/// `;` right after `{` or another `;`, outside of what macros are given.
fn semicolons(cx: &mut Cx, a: u32, x: Id, open: u32) {
    let ast = cx.ast(a);
    let t = &ast.tokens;
    let mut k = open as usize + 1;
    let end = t.data[open as usize] as usize;
    while k < end {
        // Brackets are other blocks, which have their turn, or hold no statements.
        if matches!(t.kind[k], b'(' | b'[' | b'{') {
            k = t.data[k] as usize + 1;
            continue;
        }
        if t.kind[k] == b';' && matches!(t.kind[k - 1], b';' | b'{') && t.from(k as u32) == 0 {
            let mut to = k + 1;
            while t.kind[to] == b';' {
                to += 1;
            }
            let (s, h) = if to == k + 1 { ("", "this semicolon") } else { ("s", "these semicolons") };
            let notes = vec![(NOWHERE, format!("help: remove {h}"))];
            cx.emit_at(&REDUNDANT_SEMICOLONS, (a, x), k as u32, format!("unnecessary trailing semicolon{s}"), notes);
            k = to;
            continue;
        }
        k += 1;
    }
}
