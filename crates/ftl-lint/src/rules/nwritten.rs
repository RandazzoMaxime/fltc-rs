//! Patterns, literals, comments and visibility that are written oddly: only the syntax is read.

use ftl_syntax::Kind as K;
use ftl_syntax::lex::{DOC, IDENT, TEXT};

use super::bcommon::{body_nodes, span};
use crate::{Cx, Group, Lint, Pass, Rule, lint, syntax};

static BORROWED_REF: Lint = lint("clippy::needless_borrowed_reference", Group::Complexity);
static RANGE_PARENS: Lint = lint("clippy::needless_parens_on_range_literals", Group::Style);
static OCTAL: Lint = lint("clippy::octal_escapes", Group::Suspicious);
static TABS: Lint = lint("clippy::tabs_in_doc_comments", Group::Style);
static UNSAFE_NAME: Lint = lint("clippy::unsafe_removed_from_name", Group::Style);

pub static RULES: &[Rule] = &[
    Rule { lints: &[&BORROWED_REF], pass: Pass::Item(borrowed_ref) },
    Rule { lints: &[&RANGE_PARENS, &OCTAL], pass: Pass::Item(literals) },
    Rule { lints: &[&TABS], pass: Pass::Item(tabs) },
    Rule { lints: &[&UNSAFE_NAME], pass: Pass::Finish(unsafe_names) },
];

/// `&ref x` and `&(ref a, ref b)`
fn borrowed_ref(cx: &mut Cx) {
    let def = cx.def(cx.d);
    if def.kind != K::Fn || def.node == 0 || cx.from_macro(def.ast) {
        return;
    }
    let a = def.ast;
    let ast = cx.ast(a);
    let parts = cx.parts(cx.d);
    let mut roots: Vec<u32> = if parts[2] == 0 { vec![] } else { ast.list(parts[2]).to_vec() };
    roots.push(parts[4]);
    let mut found = vec![];
    for root in roots.into_iter().filter(|&r| r != 0) {
        let mut left = vec![(root, false)];
        while let Some((x, shared)) = left.pop() {
            let n = ast.nodes[x as usize];
            // All arms of `|` have to bind alike.
            if n.kind == K::RefPat && !shared && ast.tokens.from(n.tok) == 0 {
                let by_ref = |p: u32| ast.nodes[p as usize].kind == K::Bind && ast.nodes[p as usize].b == 1 && ast.nodes[p as usize].a == 0;
                let inner = ast.nodes[n.a as usize];
                let sub: Option<(&[u32], &str)> = match inner.kind {
                    K::Bind if by_ref(n.a) => found_one(&mut found, x, "this pattern takes a reference on something that is being dereferenced"),
                    K::SlicePat => Some((ast.list(inner.a), "dereferencing a slice pattern where every element takes a reference")),
                    K::TuplePat => Some((ast.list(inner.a), "dereferencing a tuple pattern where every element takes a reference")),
                    K::CallPat => Some((ast.list(inner.b), "dereferencing a tuple pattern where every element takes a reference")),
                    K::StructPat => Some((ast.list(inner.b), "dereferencing a struct pattern where every field's pattern takes a reference")),
                    _ => None,
                };
                if let Some((list, text)) = sub {
                    let mut refs = 0;
                    let all = list.iter().all(|&p| {
                        let mut p = p;
                        if ast.nodes[p as usize].kind == K::FieldPat && ast.nodes[p as usize].a != 0 {
                            p = ast.nodes[p as usize].a;
                        }
                        match ast.nodes[p as usize].kind {
                            K::Wild | K::Rest => true,
                            _ => {
                                refs += 1;
                                by_ref(p)
                            }
                        }
                    });
                    if all && refs > 0 {
                        found.push((x, text));
                    }
                }
            }
            let shared = shared || n.kind == K::Or;
            syntax::children(ast, x, &mut |y| left.push((y, shared)));
        }
    }
    found.sort_unstable_by_key(|f| ast.nodes[f.0 as usize].tok);
    for (x, text) in found {
        cx.emit(&BORROWED_REF, (a, x), text, vec![]);
    }
}

fn found_one<T>(found: &mut Vec<(u32, &'static str)>, x: u32, text: &'static str) -> Option<T> {
    found.push((x, text));
    None
}

fn literals(cx: &mut Cx) {
    let Some((a, nodes)) = body_nodes(cx) else { return };
    let ast = cx.ast(a);
    let s = cx.low.c.r.s;
    for x in nodes {
        let n = ast.nodes[x as usize];
        if ast.tokens.from(n.tok) != 0 {
            continue;
        }
        match n.kind {
            K::Range | K::RangeInclusive => {
                for (end, start) in [(n.a, true), (n.b, false)] {
                    if end == 0 || ast.nodes[end as usize].kind != K::Paren {
                        continue;
                    }
                    let inner = ast.nodes[ast.nodes[end as usize].a as usize];
                    if inner.kind != K::Literal || ast.tokens.from(inner.tok) != 0 {
                        continue;
                    }
                    let from = ast.tokens.start[inner.tok as usize] as usize;
                    let text = s.text.get(from..).unwrap_or("");
                    // `(1.)..2` needs them.
                    let digits = text.find(|c: char| !(c.is_ascii_digit() || c == '_' || c == '.')).unwrap_or(text.len());
                    let float = text.starts_with(|c: char| c.is_ascii_digit()) && text[..digits].contains('.');
                    if !(start && float) {
                        cx.emit(&RANGE_PARENS, (a, end), "needless parenthesis on range literals can be removed", vec![]);
                    }
                }
            }
            K::Literal if ast.tokens.kind[n.tok as usize] == TEXT => octal(cx, a, n.tok),
            _ => {}
        }
    }
}

fn octal(cx: &mut Cx, a: u32, tok: u32) {
    let t = &cx.ast(a).tokens;
    let s = cx.low.c.r.s;
    let from = t.start[tok as usize] as usize;
    let text = s.text.get(from..).unwrap_or("");
    if !(text.starts_with('"') || text.starts_with("b\"") || text.starts_with("c\"")) {
        return;
    }
    let bytes = text.as_bytes();
    let mut k = text.find('"').unwrap_or(0) + 1;
    while k < bytes.len() && bytes[k] != b'"' {
        if bytes[k] != b'\\' {
            k += 1;
            continue;
        }
        if bytes.get(k + 1) == Some(&b'0') && bytes.get(k + 2).is_some_and(|c| (b'0'..=b'7').contains(c)) {
            let notes = vec![(crate::NOWHERE, "help: octal escapes are not supported, `\\0` is always null".into())];
            cx.emit(&OCTAL, (u32::MAX, (from + k) as u32), "octal-looking escape in a literal", notes);
            k += 1;
        }
        k += 2;
    }
}

fn tabs(cx: &mut Cx) {
    let def = cx.def(cx.d);
    // Variants are walked with their enum.
    if def.node == 0 || def.kind == K::Variant || def.kind == K::Block || cx.from_macro(def.ast) {
        return;
    }
    let a = def.ast;
    let ast = cx.ast(a);
    let s = cx.low.c.r.s;
    let mut lists = crate::around(cx, a, def.node);
    syntax::walk(ast, def.node, &mut |x| {
        let n = ast.nodes[x as usize];
        if n.kind == K::With {
            lists.push(n.a);
        }
        // Other definitions are looked at on their own.
        x == def.node || !matches!(n.kind, K::Fn | K::Impl | K::Mod | K::Trait | K::Block | K::Const | K::Static | K::Struct | K::Enum)
    });
    let mut found = vec![];
    for list in lists {
        for &attr in ast.list(list) {
            let tok = ast.nodes[attr as usize].tok as usize;
            if ast.tokens.kind[tok] != DOC || ast.tokens.from(tok as u32) != 0 {
                continue;
            }
            let from = ast.tokens.start[tok] as usize;
            let text = s.text.get(from..).unwrap_or("");
            let end = if text.starts_with("/*") { text.find("*/").unwrap_or(0) } else { text.find('\n').unwrap_or(text.len()) };
            let bytes = &text.as_bytes()[..end];
            let mut k = 3;
            while k < bytes.len() {
                if bytes[k] == b'\t' {
                    found.push((from + k) as u32);
                    while bytes.get(k) == Some(&b'\t') {
                        k += 1;
                    }
                }
                k += 1;
            }
        }
    }
    for at in found {
        cx.emit(&TABS, (u32::MAX, at), "using tabs in doc comments is not recommended", vec![]);
    }
}

/// `use std::cell::UnsafeCell as Cell;`
fn unsafe_names(cx: &mut Cx, _: &[crate::Fact]) {
    let root = cx.d;
    let mut modules: Vec<u32> = cx.defs().filter(|&d| cx.def(d).kind == K::Mod && d != root).collect();
    modules.insert(0, root);
    for d in modules {
        unsafe_name(cx, d);
    }
}

fn unsafe_name(cx: &mut Cx, d: u32) {
    let def = cx.def(d);
    let (a, root) = match cx.low.c.r.s.inside.get(&(def.ast, def.node)).copied() {
        Some(f) => (f, cx.ast(f).root),
        None if def.node == 0 => (def.ast, cx.ast(def.ast).root),
        None => (def.ast, def.node),
    };
    if cx.from_macro(a) {
        return;
    }
    let ast = cx.ast(a);
    let mut uses = vec![];
    syntax::walk(ast, root, &mut |x| {
        if ast.nodes[x as usize].kind == K::Use {
            uses.push((a, x));
        }
        // Those of inner modules are theirs.
        x == root || !matches!(ast.nodes[x as usize].kind, K::Mod | K::Use)
    });
    for (a, x) in uses {
        let ast = cx.ast(a);
        let (first, last) = span(cx, a, x);
        let t = &ast.tokens;
        for k in first..=last {
            if cx.text_or(a, k as u32) != "as" || t.kind.get(k + 1) != Some(&IDENT) || k == 0 || t.kind[k - 1] != IDENT {
                continue;
            }
            let (old, new) = (cx.text(a, k as u32 - 1), cx.text(a, k as u32 + 1));
            let has = |name: &str| name.contains("Unsafe") || name.contains("unsafe");
            if new != "_" && has(old) && !has(new) {
                // A `use` is no definition: its attributes are looked at here.
                let lists = crate::around(cx, a, x);
                let krate = cx.krate();
                let set = lists.into_iter().flat_map(|l| crate::levels::attributes(cx.low, krate, a, l)).find(|s| crate::levels::covers(&s.1.name, &UNSAFE_NAME));
                if let Some((tok, set)) = &set
                    && set.level == crate::Level::Allow
                {
                    if set.expect {
                        cx.fact(format!("fulfilled {a} {tok}"));
                    }
                    continue;
                }
                let text = format!("removed `unsafe` from the name of `{old}` in use as `{new}`");
                cx.emit_in(d, &UNSAFE_NAME, (a, x), text, vec![]);
            }
        }
    }
}
