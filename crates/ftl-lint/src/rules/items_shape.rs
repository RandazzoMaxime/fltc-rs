//! What an item says about how it may change: exhaustive exports and empty brackets.

use ftl_syntax::Kind as K;
use ftl_syntax::lex::IDENT;

use crate::exports::Exports;
use crate::{Cx, Fact, Group, Lint, NOWHERE, Pass, Rule, lint};

static ENUMS: Lint = lint("clippy::exhaustive_enums", Group::Restriction);
static STRUCTS: Lint = lint("clippy::exhaustive_structs", Group::Restriction);
static EMPTY: Lint = lint("clippy::empty_structs_with_brackets", Group::Restriction);

pub static RULES: &[Rule] =
    &[Rule { lints: &[&ENUMS, &STRUCTS], pass: Pass::Finish(exhaustive) }, Rule { lints: &[&EMPTY], pass: Pass::Item(empty) }];

fn exhaustive(cx: &mut Cx, facts: &[Fact]) {
    let mut exports = Exports::new(cx, facts).as_library();
    let defs: Vec<u32> = cx.defs().collect();
    let root = cx.low.c.r.roots[cx.krate() as usize];
    for d in defs {
        let def = cx.def(d);
        if !matches!(def.kind, K::Enum | K::Struct) || def.node == 0 || cx.from_macro(def.ast) || !exports.has(cx, d) {
            continue;
        }
        let ast = cx.ast(def.ast);
        let mut fixed = false;
        if def.attrs != 0 {
            cx.low.c.r.s.attributes(def.krate as usize, ast, def.attrs, |k| {
                fixed |= ast.tokens.kind[k] == IDENT && cx.text(def.ast, k as u32) == "non_exhaustive";
            });
        }
        if fixed {
            continue;
        }
        cx.d = d;
        let v = Exports::visibility(cx, d);
        let tok = ast.nodes[def.node as usize].tok;
        let start = if v != 0 { (def.ast, v) } else { (u32::MAX, cx.low.c.r.s.token_at(def.ast, tok - 1)) };
        let help = vec![(NOWHERE, "help: try adding #[non_exhaustive]".to_string())];
        if def.kind == K::Enum {
            cx.emit_shown(&ENUMS, (def.ast, def.node), start, "exported enums should not be exhaustive", help);
            continue;
        }
        let body = cx.parts(d)[2];
        // A field with a default value may be left out already.
        let fields = if body == 0 { &[][..] } else { ast.list(ast.nodes[body as usize].a) };
        let session = cx.low.c.r.s;
        let defaulted = |f: u32| {
            let mut last = 0;
            crate::syntax::walk(ast, f, &mut |x| {
                last = last.max(ast.nodes[x as usize].tok);
                true
            });
            ast.tokens.kind.get(last as usize + 1) == Some(&b'=') || crate::syntax::snippet(session, def.ast, f).contains(" = ")
        };
        if fields.iter().any(|&f| defaulted(f)) {
            continue;
        }
        let public = body == 0 || {
            ast.list(ast.nodes[body as usize].a).iter().filter_map(|&f| cx.low.c.r.strip(def.ast, f)).all(|f| {
                let n = ast.nodes[f as usize];
                n.kind == K::Field && n.a != 0 && ast.nodes[n.a as usize].a == 0
            })
        };
        if public {
            cx.emit_shown(&STRUCTS, (def.ast, def.node), start, "exported structs should not be exhaustive", help);
        }
    }
    cx.d = root;
}

fn empty(cx: &mut Cx) {
    let def = cx.def(cx.d);
    if def.kind != K::Struct || def.node == 0 || cx.from_macro(def.ast) || cx.derived(def.ast) {
        return;
    }
    let ast = cx.ast(def.ast);
    let body = cx.parts(cx.d)[2];
    if body == 0 || !ast.list(ast.nodes[body as usize].a).is_empty() {
        return;
    }
    let open = ast.nodes[body as usize].tok;
    let t = &ast.tokens;
    let close = if matches!(t.kind[open as usize], b'{' | b'(') { t.data[open as usize] } else { return };
    // Brackets around a comment or a `cfg` are not empty.
    let s = cx.low.c.r.s;
    let (from, to) = (s.token_at(def.ast, open) as usize, s.token_at(def.ast, close) as usize);
    if !s.text[from + 1..to].trim().is_empty() {
        return;
    }
    let help = vec![(NOWHERE, "help: remove the brackets".to_string())];
    cx.emit_shown(&EMPTY, (def.ast, def.node), (u32::MAX, from as u32), "found empty brackets on struct declaration", help);
}
