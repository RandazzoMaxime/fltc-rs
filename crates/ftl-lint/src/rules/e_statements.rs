//! What stands where in a block, and what casts and ends it.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Tree};
use ftl_types::ty::Kind;

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, attrs, exprs, lint, syntax};

static SEMICOLON: Lint = lint("clippy::semicolon_if_nothing_returned", Group::Pedantic);
static ITEMS: Lint = lint("clippy::items_after_statements", Group::Pedantic);
static AS: Lint = lint("clippy::as_conversions", Group::Restriction);

pub static RULES: &[Rule] = &[
    Rule { lints: &[&SEMICOLON, &AS], pass: Pass::Body(ends) },
    Rule { lints: &[&ITEMS], pass: Pass::Item(items_after_statements) },
];

fn ends(cx: &mut Cx, tree: &Tree) {
    if cx.derived(cx.def(cx.d).ast) {
        return;
    }
    for (k, x) in tree.exprs.iter().enumerate() {
        let at = tree.spans[k];
        // A cast counts in the arguments of a macro too, where it stands as it was written.
        if !cx.by_user(at) || cx.from_macro(at.0) && !matches!(x.e, E::Cast(_)) {
            continue;
        }
        let ast = cx.ast(at.0);
        let n = ast.nodes[at.1 as usize];
        match x.e {
            E::Cast(_) if n.kind == K::Cast => {
                let shown = exprs::start(cx, at.0, at.1);
                cx.emit_shown(&AS, at, shown, "using a potentially dangerous silent `as` conversion", vec![(NOWHERE, "help: consider using a safe wrapper for this conversion".into())]);
            }
            E::Block(_, Some(tail)) if n.kind == K::Block && n.a != 0 => {
                let ty = tree.exprs[tail as usize].ty;
                if !matches!(cx.kind(ty), Kind::Tuple(l) if cx.low.c.t.get(l).is_empty()) {
                    continue;
                }
                let Some(&last) = ast.list(n.a).last() else { continue };
                let t = &ast.tokens;
                let open = n.tok as usize;
                if t.kind[open] != b'{' || matches!(ast.nodes[attrs::unwrap(ast, last) as usize].kind, K::Semi | K::Let) {
                    continue;
                }
                let s = cx.low.c.r.s;
                let text = syntax::snippet(s, at.0, last);
                let end = t.data[open] as usize;
                let whole = &s.text[t.start[open] as usize..t.start[end] as usize];
                if !text.ends_with(['}', ';']) && whole.contains('\n') {
                    let text = "consider adding a `;` to the last statement for consistent formatting";
                    cx.emit(&SEMICOLON, (at.0, last), text, vec![(NOWHERE, "help: add a `;` here".into())]);
                }
            }
            _ => {}
        }
    }
}

fn items_after_statements(cx: &mut Cx) {
    let def = cx.def(cx.d);
    if def.node == 0 || cx.from_macro(def.ast) || !matches!(def.kind, K::Fn | K::Const | K::Static) {
        return;
    }
    let ast = cx.ast(def.ast);
    let mut found = vec![];
    syntax::walk(ast, def.node, &mut |x| {
        let n = ast.nodes[x as usize];
        // Items in it are looked at by themselves.
        if x != def.node && matches!(n.kind, K::Fn | K::Impl | K::Mod | K::Trait) {
            return false;
        }
        if n.kind == K::Block && n.a != 0 {
            let mut statement = false;
            for &y in ast.list(n.a) {
                let Some(y) = cx.low.c.r.strip(def.ast, y) else { continue };
                let item = matches!(
                    ast.nodes[y as usize].kind,
                    K::Fn | K::Struct | K::Enum | K::Union | K::Trait | K::Impl | K::TypeAlias | K::Const | K::Static | K::Mod | K::Use | K::ExternCrate
                );
                match ast.nodes[y as usize].kind {
                    _ if item && statement => found.push(y),
                    K::MacroDef => {}
                    _ => statement |= !item,
                }
            }
        }
        true
    });
    for y in found {
        let parts = ast.list(ast.nodes[y as usize].a.max(1));
        let kind = ast.nodes[y as usize].kind;
        // From `pub`, if it is written.
        let start = match kind {
            K::Fn | K::Struct | K::Enum | K::Union | K::Trait | K::TypeAlias | K::Const | K::Static | K::Mod | K::Use => parts.first().copied().filter(|&v| v != 0),
            _ => None,
        };
        let text = "adding items after statements is confusing, since items exist from the start of the scope";
        // The keyword is before the name.
        if start.is_none() && matches!(kind, K::Struct | K::Enum | K::Union | K::Trait | K::Const | K::Static | K::Mod | K::TypeAlias) {
            let mut tok = ast.nodes[y as usize].tok - 1;
            while cx.text_or(def.ast, tok) == "mut" {
                tok -= 1;
            }
            let shown = (u32::MAX, cx.low.c.r.s.token_at(def.ast, tok));
            cx.emit_shown(&ITEMS, (def.ast, y), shown, text, vec![]);
        } else {
            cx.emit(&ITEMS, (def.ast, start.unwrap_or(y)), text, vec![]);
        }
    }
}
