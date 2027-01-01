//! `unused_doc_comments` on statements, `unreachable_patterns` after an arm that takes all,
//! `field_reassign_with_default` and `cloned_ref_to_slice_refs`.

use ftl_syntax::Kind as K;
use ftl_syntax::lex::{DOC, IDENT};
use ftl_types::tree::{E, Id, P, Stmt, Tree};
use ftl_types::ty::Kind;

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint, syntax};

static UNUSED_DOC_COMMENTS: Lint = lint("unused_doc_comments", Group::Rustc);
static UNREACHABLE_PATTERNS: Lint = lint("unreachable_patterns", Group::Rustc);
static FIELD_REASSIGN: Lint = lint("clippy::field_reassign_with_default", Group::Style);
static CLONED_REF_TO_SLICE: Lint = lint("clippy::cloned_ref_to_slice_refs", Group::Perf);

pub static RULES: &[Rule] = &[
    Rule { lints: &[&UNUSED_DOC_COMMENTS], pass: Pass::Item(doc_comments) },
    Rule { lints: &[&UNREACHABLE_PATTERNS, &FIELD_REASSIGN, &CLONED_REF_TO_SLICE], pass: Pass::Body(body) },
];

fn doc_comments(cx: &mut Cx) {
    let a = cx.def(cx.d).ast;
    let nodes = super::statements::written(cx);
    let ast = cx.ast(a);
    let t = &ast.tokens;
    for x in nodes {
        let n = ast.nodes[x as usize];
        if n.kind != K::With || x == cx.def(cx.d).node {
            continue;
        }
        let inner = ast.nodes[n.b as usize].kind;
        if super::names::is_item(inner) || matches!(inner, K::With | K::Use | K::MacroDef | K::ExternBlock | K::Field | K::Variant | K::Param) {
            continue;
        }
        let doc = ast.list(n.a).iter().map(|&y| ast.nodes[y as usize].tok).find(|&k| t.kind[k as usize] == DOC && t.from(k) == 0);
        if let Some(tok) = doc
            // `//!` documents what it is in.
            && t.data[tok as usize] == 0
        {
            cx.emit_at(&UNUSED_DOC_COMMENTS, (a, x), tok, "unused doc comment", vec![]);
        }
    }
}

/// Where an expression was written in the source of the current definition.
fn place(cx: &Cx, tree: &Tree, x: Id) -> Option<(u32, u32)> {
    let (a, node) = tree.spans[x as usize];
    (node != 0 && !cx.from_macro(a) && cx.ast(a).tokens.from(cx.ast(a).nodes[node as usize].tok) == 0).then_some((a, node))
}

/// Whether a local is bound with `mut`.
fn is_mut(cx: &Cx, l: u32) -> bool {
    let Some(&(a, tok)) = cx.low.c.r.locals.get(l as usize) else { return true };
    tok > 0 && cx.text_or(a, tok - 1) == "mut"
}

fn catches_all(tree: &Tree, p: u32) -> bool {
    matches!(tree.pats[p as usize].p, P::Wild | P::Bind(_, _, None))
}

/// The local that `let mut x = Default::default()` or `T::default()` binds, and its struct of this crate.
fn default_let(cx: &mut Cx, tree: &Tree, s: &Stmt) -> Option<u32> {
    let Stmt::Let(p, Some(v), None) = s else { return None };
    let P::Bind(l, ftl_types::tree::By::Value, None) = tree.pats[*p as usize].p else { return None };
    let E::Call(f, args) = &tree.exprs[*v as usize].e else { return None };
    let d = cx.called(tree, *f)?;
    if !args.is_empty() || cx.name(d) != "default" || !matches!(cx.method_of(d), Some(crate::MethodOf::Trait("Default", "core"))) {
        return None;
    }
    let Kind::Adt(t, _) = cx.kind(tree.exprs[*v as usize].ty) else { return None };
    // Of another crate, only what has a literal from here: no hidden or later fields.
    let here = cx.def(t).krate == cx.krate();
    if cx.def(t).kind != K::Struct || !here && (matches!(cx.crate_of(t), "core" | "alloc" | "std") || crate::help::has_attr(cx, t, "non_exhaustive")) {
        return None;
    }
    // A literal of the struct has to be able to name its private fields.
    let mut module = cx.parent(cx.d);
    while module != 0 && module != cx.def(t).parent && cx.def(module).krate == cx.krate() {
        module = cx.parent(module);
    }
    let public = cx.low.c.fields(t).iter().all(|f| f.vis != 0 && cx.ast(cx.def(t).ast).nodes[f.vis as usize].a == 0);
    (here && module == cx.def(t).parent || public).then_some(l)
}

fn mentions(cx: &Cx, tree: &Tree, x: Id, l: u32) -> bool {
    let Some((a, node)) = place(cx, tree, x) else { return true };
    let (at, tok) = cx.low.c.r.locals[l as usize];
    let ast = cx.ast(a);
    let name = cx.ast(at).tokens.data[tok as usize];
    let mut found = false;
    syntax::walk(ast, node, &mut |y| {
        let n = ast.nodes[y as usize];
        found |= matches!(n.kind, K::Path | K::Segment | K::FieldOf) && ast.tokens.kind[n.tok as usize] == IDENT && ast.tokens.data[n.tok as usize] == name;
        // Of what a macro is given, the words are looked at.
        if n.kind == K::MacroCall {
            let word = cx.text(at, tok);
            found |= crate::help::call_text(cx, (a, y)).split(|c: char| !c.is_alphanumeric() && c != '_').any(|w| w == word);
        }
        !found
    });
    found
}

fn body(cx: &mut Cx, tree: &Tree) {
    for x in 0..tree.exprs.len() as Id {
        match &tree.exprs[x as usize].e {
            E::Match(_, arms) => {
                let written = place(cx, tree, x).is_some_and(|(a, node)| cx.ast(a).nodes[node as usize].kind == K::Match);
                if !written {
                    continue;
                }
                let Some(first) = arms.iter().position(|a| a.1.is_none() && catches_all(tree, a.0)) else { continue };
                for &(p, ..) in &arms[first + 1..] {
                    let Some(&(a, node)) = tree.pat_spans.get(p as usize) else { continue };
                    if node != 0 && !cx.from_macro(a) {
                        let tok = syntax::first_token(cx.ast(a), node);
                        cx.emit_at(&UNREACHABLE_PATTERNS, (a, node), tok, "unreachable pattern", vec![]);
                    }
                }
            }
            E::Block(stmts, _) => {
                for k in 1..stmts.len() {
                    let Some(l) = default_let(cx, tree, &stmts[k - 1]) else { continue };
                    let (mut first, mut uses_it) = (None, false);
                    for s in &stmts[k..] {
                        let Stmt::Expr(y) = *s else { break };
                        let E::Assign(to, value) = tree.exprs[y as usize].e else { break };
                        let E::Field(base, _) = tree.exprs[to as usize].e else { break };
                        if !matches!(tree.exprs[base as usize].e, E::Local(b) if b == l) {
                            break;
                        }
                        // One that reads the value cannot go into its literal.
                        uses_it |= mentions(cx, tree, value, l);
                        first = first.or(Some(y));
                    }
                    if let Some(y) = first
                        && !uses_it
                        && let Some((a, node)) = place(cx, tree, y)
                    {
                        let tok = syntax::first_token(cx.ast(a), node);
                        let text = "field assignment outside of initializer for an instance created with Default::default()";
                        cx.emit_at(&FIELD_REASSIGN, (a, node), tok, text, vec![]);
                    }
                }
            }
            E::Ref(false, array) => {
                let E::Array(l) = &tree.exprs[*array as usize].e else { continue };
                let &[one] = &l[..] else { continue };
                let E::Call(f, args) = &tree.exprs[one as usize].e else { continue };
                let (Some(d), &[of]) = (cx.called(tree, *f), &args[..]) else { continue };
                if cx.name(d) != "clone" || !matches!(cx.method_of(d), Some(crate::MethodOf::Trait("Clone", "core"))) {
                    continue;
                }
                // Of a place: what is made anew would be gone too early.
                let mut source = of;
                while let E::Ref(_, y) | E::Field(y, _) | E::Deref(y) = tree.exprs[source as usize].e {
                    source = y;
                }
                // What may still change cannot be borrowed in place of the copy.
                if matches!(tree.exprs[source as usize].e, E::Local(l) if !is_mut(cx, l))
                    && let Some((a, node)) = place(cx, tree, x)
                    && cx.ast(a).nodes[node as usize].kind == K::Ref
                    && cx.msrv_is(1, 28)
                {
                    let tok = syntax::first_token(cx.ast(a), node);
                    let notes = vec![(NOWHERE, "help: try: `std::slice::from_ref`".into())];
                    cx.emit_at(&CLONED_REF_TO_SLICE, (a, node), tok, "unnecessary use of `clone` to create a slice from a reference", notes);
                }
            }
            _ => {}
        }
    }
}
