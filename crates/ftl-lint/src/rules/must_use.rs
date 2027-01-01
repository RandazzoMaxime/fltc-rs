//! `unused_must_use`, `path_statements` and `unreachable_code`: statements of a typed body.

use std::collections::HashSet;

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Stmt, Tree};
use ftl_types::ty::Kind;

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint, syntax};

static UNUSED_MUST_USE: Lint = lint("unused_must_use", Group::Rustc);
static PATH_STATEMENTS: Lint = lint("path_statements", Group::Rustc);
static UNREACHABLE_CODE: Lint = lint("unreachable_code", Group::Rustc);

pub static RULES: &[Rule] = &[Rule { lints: &[&UNUSED_MUST_USE, &PATH_STATEMENTS, &UNREACHABLE_CODE], pass: Pass::Body(body) }];

fn body(cx: &mut Cx, tree: &Tree) {
    let def = cx.def(cx.d);
    if cx.from_macro(def.ast) || def.node == 0 {
        return;
    }
    // The expressions that are written with a `;` after them.
    let nodes = super::statements::written(cx);
    let ast = cx.ast(def.ast);
    let semi: HashSet<u32> = nodes.iter().map(|&x| ast.nodes[x as usize]).filter(|n| n.kind == K::Semi).map(|n| n.a).collect();
    // Where an expression was written, if that is in the source of this definition.
    let written = |cx: &Cx, x: Id| {
        let (a, node) = tree.spans[x as usize];
        (a == def.ast && node != 0 && cx.ast(a).tokens.from(cx.ast(a).nodes[node as usize].tok) == 0).then_some((a, node))
    };
    for x in &tree.exprs {
        let E::Block(stmts, end) = &x.e else { continue };
        let mut gone = false;
        for s in stmts {
            if gone {
                let first = match s {
                    Stmt::Expr(y) => Some(*y),
                    Stmt::Let(_, v, _) | Stmt::Super(_, v) => *v,
                };
                if let Some(at) = first.and_then(|y| written(cx, y)) {
                    let at = match s {
                        Stmt::Expr(_) => at,
                        // The statement, not its value.
                        _ => nodes.iter().copied().find(|&n| ast.nodes[n as usize].kind == K::Let && ast.list(ast.nodes[n as usize].a)[2] == at.1).map_or(at, |n| (at.0, n)),
                    };
                    cx.emit(&UNREACHABLE_CODE, at, "unreachable statement", vec![]);
                }
                break;
            }
            let Stmt::Expr(y) = s else { continue };
            if let Some(at) = written(cx, *y) {
                gone = matches!(cx.kind(tree.exprs[*y as usize].ty), Kind::Never);
                if semi.contains(&at.1) {
                    statement(cx, tree, *y, at);
                }
            }
        }
        if gone
            && !stmts.iter().rev().skip(1).any(|s| matches!(s, Stmt::Expr(y) if matches!(cx.kind(tree.exprs[*y as usize].ty), Kind::Never) && written(cx, *y).is_some()))
            && let Some(at) = end.and_then(|y| written(cx, y))
        {
            cx.emit(&UNREACHABLE_CODE, at, "unreachable expression", vec![]);
        }
    }
}

/// An expression whose value nothing takes.
fn statement(cx: &mut Cx, tree: &Tree, y: Id, at: (u32, u32)) {
    let ast = cx.ast(at.0);
    let n = ast.nodes[at.1 as usize];
    let ty = tree.exprs[y as usize].ty;
    let operator = match n.kind {
        K::Eq | K::Ne | K::Lt | K::Gt | K::Le | K::Ge => Some("comparison"),
        K::Add | K::Sub | K::Mul | K::Div | K::Rem => Some("arithmetic operation"),
        K::And | K::LogicOr => Some("logical operation"),
        K::BitAnd | K::BitXor | K::BitOr | K::Shl | K::Shr => Some("bit operation"),
        K::Neg | K::Not | K::Deref => Some("unary operation"),
        _ => None,
    };
    let discard = || vec![(NOWHERE, "help: if you wish to disregard this recommendation, use `let _ = ...` to ignore the value".to_string())];
    if let Some(what) = operator {
        let from = syntax::first_token(ast, at.1);
        cx.emit_at(&UNUSED_MUST_USE, at, from, format!("unused {what} that must be used"), discard());
        return;
    }
    if n.kind == K::Path {
        // What has a destructor is dropped here, which is another message: nothing is said of it.
        if matches!(cx.kind(ty), Kind::Prim(_) | Kind::Ref(..) | Kind::Ptr(..) | Kind::FnDef(..)) {
            cx.emit(&PATH_STATEMENTS, at, "path statement with no effect", vec![]);
        }
        return;
    }
    if let Kind::Adt(d, _) = cx.kind(ty)
        && must_use(cx, d)
    {
        let text = format!("unused `{}` that must be used", path(cx, d));
        cx.emit(&UNUSED_MUST_USE, at, text, discard());
        return;
    }
    if !matches!(n.kind, K::Call | K::Method) {
        return;
    }
    let called = match &tree.exprs[y as usize].e {
        E::Call(f, _) => cx.called(tree, *f),
        _ => None,
    };
    if let Some(d) = called
        && must_use(cx, d)
    {
        let text = format!("unused return value of `{}` that must be used", path(cx, d));
        cx.emit(&UNUSED_MUST_USE, at, text, discard());
    }
}

/// Whether a definition has `#[must_use]`.
fn must_use(cx: &Cx, d: u32) -> bool {
    has_attribute(cx, d, "must_use").is_some()
}

/// The tree and token of the attribute of this name on a definition.
pub fn has_attribute(cx: &Cx, d: u32, name: &str) -> Option<(u32, u32)> {
    let def = cx.def(d);
    if def.node == 0 {
        return None;
    }
    let ast = cx.ast(def.ast);
    let mut found = None;
    for list in crate::around(cx, def.ast, def.node) {
        cx.low.c.r.s.attributes(def.krate as usize, ast, list, |at| {
            if cx.text_or(def.ast, at as u32) == name {
                found = Some((def.ast, at as u32));
            }
        });
    }
    found
}

/// The path that messages name a definition by: without private modules, and of `core` as of `std`.
pub fn path(cx: &mut Cx, d: u32) -> String {
    let def = cx.def(d);
    let mut names = vec![cx.name(d).to_string()];
    let mut x = def.parent;
    while x != 0 {
        let p = cx.def(x);
        match p.kind {
            K::File => break,
            K::Impl => {
                let this = cx.low.c.implementation(x).this;
                let this = cx.peel(this);
                if let Kind::Adt(t, _) = cx.kind(this) {
                    names.push(cx.name(t).to_string());
                    x = cx.def(t).parent;
                    continue;
                }
            }
            K::Mod => {
                let public = cx.krate() == p.krate || cx.parts(x)[0] != 0 && has_attribute(cx, x, "unstable").is_none();
                if public {
                    names.push(cx.name(x).to_string());
                }
            }
            K::Block => {
                x = cx.parent(d);
                names.push(cx.name(x).to_string());
                x = cx.def(x).parent;
                continue;
            }
            _ => names.push(cx.name(x).to_string()),
        }
        x = p.parent;
    }
    if def.krate != cx.krate() {
        let krate = cx.crate_of(d);
        names.push(if matches!(krate, "core" | "alloc") { "std".into() } else { krate.to_string() });
    }
    names.reverse();
    names.join("::")
}
