//! `let _`, and calls that are usually meant otherwise.

use ftl_syntax::Kind as K;
use ftl_syntax::lex::IDENT;
use ftl_types::tree::{E, Tree};
use ftl_types::ty::Kind;

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static UNTYPED: Lint = lint("clippy::let_underscore_untyped", Group::Restriction);
static MUST_USE: Lint = lint("clippy::let_underscore_must_use", Group::Restriction);
static CREATE_DIR: Lint = lint("clippy::create_dir", Group::Restriction);

pub static RULES: &[Rule] = &[Rule { lints: &[&UNTYPED, &MUST_USE, &CREATE_DIR], pass: Pass::Body(lets) }];

fn must_use(cx: &Cx, d: u32) -> bool {
    let def = cx.def(d);
    let mut found = false;
    if def.attrs != 0 {
        let ast = cx.ast(def.ast);
        cx.low.c.r.s.attributes(def.krate as usize, ast, def.attrs, |k| {
            found |= ast.tokens.kind[k] == IDENT && cx.text(def.ast, k as u32) == "must_use";
        });
    }
    found
}

/// Whether a type has no values: `!` or an enum without variants.
pub(super) fn empty(cx: &Cx, t: ftl_types::ty::Ty) -> bool {
    match cx.kind(t) {
        Kind::Never => true,
        Kind::Adt(d, _) if cx.def(d).kind == K::Enum => cx.ast(cx.def(d).ast).list(cx.parts(d)[2]).is_empty(),
        _ => false,
    }
}

fn lets(cx: &mut Cx, tree: &Tree) {
    if cx.derived(cx.def(cx.d).ast) {
        return;
    }
    let written = crate::exprs::written(tree);
    let mut seen = std::collections::HashSet::new();
    for (k, x) in tree.exprs.iter().enumerate() {
        let at = tree.spans[k];
        if cx.from_macro(at.0) {
            continue;
        }
        if matches!(x.e, E::Fn)
            && let Kind::FnDef(d, _) = cx.kind(x.ty)
            && cx.name(d) == "create_dir"
            && cx.crate_of(d) == "std"
        {
            // The call, not its name, is what is shown.
            let ast = cx.ast(at.0);
            if let Some(call) = (0..ast.nodes.len() as u32).find(|&c| ast.nodes[c as usize].kind == K::Call && ast.nodes[c as usize].a == at.1) {
                let help = vec![(NOWHERE, "help: consider calling `std::fs::create_dir_all` instead".to_string())];
                let shown = crate::exprs::start(cx, at.0, call);
                cx.emit_shown(&CREATE_DIR, at, shown, "calling `std::fs::create_dir` where there may be a better way", help);
            }
        }
    }
    // The `let`s of the body, by the blocks that it has.
    let ast_of: std::collections::BTreeSet<u32> = tree.spans.iter().map(|s| s.0).collect();
    for &(a, x) in tree.spans.iter() {
        let ast = cx.ast(a);
        let n = ast.nodes[x as usize];
        if n.kind != K::Block || n.a == 0 || cx.from_macro(a) || !ast_of.contains(&a) || !seen.insert((a, x)) {
            continue;
        }
        for &s in ast.list(n.a) {
            let Some(s) = cx.low.c.r.strip(a, s) else { continue };
            let n = ast.nodes[s as usize];
            if n.kind != K::Let {
                continue;
            }
            let parts = ast.list(n.a);
            let (pattern, ty, value) = (parts[0], parts[1], parts[2]);
            if ast.nodes[pattern as usize].kind != K::Wild || value == 0 {
                continue;
            }
            let init = written.get(&(a, value)).map(|&i| &tree.exprs[i as usize]);
            let at = (a, s);
            // With an error that cannot be, `Result<T, !>` is as good as `T`.
            let ty_of = init.map(|e| e.ty).map(|t| match cx.kind(t) {
                Kind::Adt(d, args) if cx.name(d) == "Result" => match cx.low.c.t.get(args) {
                    &[ok, error] if empty(cx, error) => ok,
                    _ => t,
                },
                _ => t,
            });
            let adt = ty_of.and_then(|t| match cx.kind(t) {
                Kind::Adt(d, _) => Some(d),
                _ => None,
            });
            if adt.is_some_and(|d| must_use(cx, d)) {
                let help = vec![(NOWHERE, "help: consider explicitly using expression value".to_string())];
                cx.emit(&MUST_USE, at, "non-binding `let` on an expression with `#[must_use]` type", help);
            } else if let Some(d) = init.and_then(|e| match e.e {
                E::Call(f, _) | E::CallTrait(_, f, _) => match cx.kind(tree.exprs[f as usize].ty) {
                    Kind::FnDef(d, _) => Some(d),
                    _ => None,
                },
                _ => None,
            }) && must_use(cx, d)
                && ty_of == init.map(|e| e.ty)
            {
                let help = vec![(NOWHERE, "help: consider explicitly using function result".to_string())];
                cx.emit(&MUST_USE, at, "non-binding `let` on a result of a `#[must_use]` function", help);
            }
            // A closure has no type that could be written.
            // What a macro wrote is taken for that of a derive, as clippy does.
            if ty == 0 && !matches!(ast.nodes[value as usize].kind, K::Closure | K::MacroCall) {
                let help = vec![(NOWHERE, "help: consider adding a type annotation".to_string())];
                cx.emit(&UNTYPED, at, "non-binding `let` without a type annotation", help);
            }
        }
    }
}
