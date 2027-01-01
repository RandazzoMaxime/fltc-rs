//! `int_plus_one`, `almost_complete_range`, `byte_char_slices` and `let_with_type_underscore`: what the
//! syntax alone shows.

use ftl_syntax::Kind as K;
use ftl_syntax::ast::Id;

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, help, lint};

static INT_PLUS_ONE: Lint = lint("clippy::int_plus_one", Group::Complexity);
static ALMOST_COMPLETE: Lint = lint("clippy::almost_complete_range", Group::Suspicious);
static BYTE_SLICES: Lint = lint("clippy::byte_char_slices", Group::Style);
static TYPE_UNDERSCORE: Lint = lint("clippy::let_with_type_underscore", Group::Complexity);

pub static RULES: &[Rule] = &[Rule { lints: &[&INT_PLUS_ONE, &ALMOST_COMPLETE, &BYTE_SLICES, &TYPE_UNDERSCORE], pass: Pass::Item(written_forms) }];

fn written_forms(cx: &mut Cx) {
    let a = cx.def(cx.d).ast;
    let nodes = super::statements::written(cx);
    let ast = cx.ast(a);
    let t = &ast.tokens;
    let mut borrowed = std::collections::HashSet::new();
    for &x in &nodes {
        let n = ast.nodes[x as usize];
        if t.from(n.tok) != 0 {
            continue;
        }
        let bare = |mut x: Id| {
            while ast.nodes[x as usize].kind == K::Paren {
                x = ast.nodes[x as usize].a;
            }
            x
        };
        let text = |x: Id| help::snippet(cx, (a, bare(x)));
        match n.kind {
            K::Le | K::Ge => {
                // `x + 1`, `1 + x`, `x - 1` or `-1 + x` on one side.
                let with_one = |x: Id, kind: K| {
                    let m = ast.nodes[x as usize];
                    m.kind == kind && (text(m.b) == "1" || kind == K::Add && text(m.a) == "1")
                };
                let minus = |x: Id| with_one(x, K::Sub) && text(ast.nodes[x as usize].b) == "1" || {
                    let m = ast.nodes[x as usize];
                    m.kind == K::Add && text(m.a).replace(' ', "") == "-1"
                };
                let found = if n.kind == K::Ge { minus(n.a) || with_one(n.b, K::Add) } else { with_one(n.a, K::Add) || minus(n.b) };
                if found {
                    let text = "unnecessary `>= y + 1` or `x - 1 >=`";
                    cx.emit(&INT_PLUS_ONE, (a, x), text, vec![(NOWHERE, "help: change it to".into())]);
                }
            }
            K::Range => {
                if n.a == 0 || n.b == 0 {
                    continue;
                }
                let (low, high) = (text(n.a), text(n.b));
                let (low, high) = (low.strip_prefix('b').unwrap_or(low), high.strip_prefix('b').unwrap_or(high));
                if matches!((low, high), ("'a'", "'z'") | ("'A'", "'Z'") | ("'0'", "'9'")) {
                    cx.emit(&ALMOST_COMPLETE, (a, x), "almost complete ascii range", vec![(NOWHERE, "help: use an inclusive range".into())]);
                }
            }
            K::Ref => {
                let inner = n.a;
                if inner != 0 && byte_chars(cx, a, inner) {
                    borrowed.insert(inner);
                    cx.emit(&BYTE_SLICES, (a, x), "can be more succinctly written as a byte str", vec![(NOWHERE, "help: try".into())]);
                }
            }
            K::ArrayExpr => {
                if !borrowed.contains(&x) && byte_chars(cx, a, x) {
                    cx.emit(&BYTE_SLICES, (a, x), "can be more succinctly written as a byte str", vec![(NOWHERE, "help: try".into())]);
                }
            }
            K::Let => {
                let parts = ast.list(n.a);
                if parts[1] != 0 && help::snippet(cx, (a, parts[1])) == "_" {
                    let notes = vec![(NOWHERE, "help: remove the explicit type `_` declaration".into())];
                    cx.emit(&TYPE_UNDERSCORE, (a, x), "variable declared with type underscore", notes);
                }
            }
            _ => {}
        }
    }
}

/// An array of `b'.'` and nothing else.
fn byte_chars(cx: &Cx, a: u32, x: Id) -> bool {
    let ast = cx.ast(a);
    let n = ast.nodes[x as usize];
    if n.kind != K::ArrayExpr || n.a == 0 {
        return false;
    }
    let elements = ast.list(n.a);
    let text = help::snippet(cx, (a, x));
    !elements.is_empty() && !text.contains("//") && !text.contains("/*") && !text.contains("#[") && elements.iter().all(|&y| help::snippet(cx, (a, y)).starts_with("b'"))
}
