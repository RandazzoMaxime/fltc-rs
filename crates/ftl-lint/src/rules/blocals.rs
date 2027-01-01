//! `let x = x;`

use ftl_syntax::Kind as K;
use ftl_types::tree::{By, E, P, Stmt, Tree};
use ftl_types::ty::Kind;

use crate::{Cx, Group, Lint, Pass, Rule, lint};

static REDUNDANT_LOCALS: Lint = lint("clippy::redundant_locals", Group::Suspicious);

pub static RULES: &[Rule] = &[Rule { lints: &[&REDUNDANT_LOCALS], pass: Pass::Body(redundant_locals) }];

fn redundant_locals(cx: &mut Cx, tree: &Tree) {
    for x in &tree.exprs {
        let E::Block(ref stmts, _) = x.e else { continue };
        for s in stmts.iter() {
            let &Stmt::Let(pat, Some(value), None) = s else { continue };
            let P::Bind(_, By::Value, None) = tree.pats[pat as usize].p else { continue };
            let E::Local(old) = tree.exprs[value as usize].e else { continue };
            // What destroys something may have to stay: only what has no destructor.
            if !no_destructor(cx, tree.exprs[value as usize].ty) {
                continue;
            }
            let ((a, p), (b, v)) = (tree.pat_spans[pat as usize], tree.spans[value as usize]);
            if a != b || cx.from_macro(a) {
                continue;
            }
            let ast = cx.ast(a);
            let (p, v) = (ast.nodes[p as usize], ast.nodes[v as usize]);
            let mutable = |n: ftl_syntax::ast::Node| n.kind == K::Bind && n.b & 2 != 0;
            // `mut` may rely on the scope that the first one is in.
            if !matches!(p.kind, K::Bind | K::Path) || mutable(p) || v.kind != K::Path {
                continue;
            }
            // In a closure, `let x = x;` moves `x` into it.
            let moved = tree.exprs.iter().enumerate().any(|(k, e)| {
                matches!(e.e, E::Closure(_)) && tree.spans[k].0 == a && {
                    let mut inside = false;
                    crate::syntax::walk(ast, tree.spans[k].1, &mut |y| {
                        inside |= ast.nodes[y as usize].tok == p.tok && ast.nodes[y as usize].kind == p.kind;
                        true
                    });
                    inside
                }
            });
            if moved {
                continue;
            }
            let first = tree.pats.iter().position(|q| matches!(q.p, P::Bind(l, ..) if l == old));
            let Some((c, q)) = first.map(|k| tree.pat_spans[k]) else { continue };
            let q = cx.ast(c).nodes[q as usize];
            if mutable(q) || !matches!(q.kind, K::Bind | K::Path) {
                continue;
            }
            // `let` is right before the name.
            let tok = if p.kind == K::Bind { p.tok } else { ast.nodes[ast.list(p.a)[0] as usize].tok };
            if tok == 0 || cx.text_or(a, tok - 1) != "let" || cx.text_or(a, tok) != cx.text_or(a, v_name(ast, v)) {
                continue;
            }
            let name = cx.text(a, tok);
            let at = super::bcommon::let_at(cx, a, tok - 1);
            let help = vec![((c, q_node(tree, first)), format!("help: `{name}` is initially defined here"))];
            cx.emit(&REDUNDANT_LOCALS, at, format!("redundant redefinition of a binding `{name}`"), help);
        }
    }
}

fn no_destructor(cx: &Cx, t: ftl_types::ty::Ty) -> bool {
    match cx.kind(t) {
        Kind::Prim(_) | Kind::Ref(..) | Kind::Ptr(..) => true,
        Kind::Tuple(l) => cx.low.c.t.get(l).iter().all(|&u| no_destructor(cx, u)),
        Kind::Adt(_, args) => matches!(cx.adt(t), Some(("Option" | "Result", "core"))) && cx.low.c.t.get(args).iter().all(|&u| no_destructor(cx, u)),
        _ => false,
    }
}

fn v_name(ast: &ftl_syntax::Ast, path: ftl_syntax::ast::Node) -> u32 {
    ast.nodes[ast.list(path.a)[0] as usize].tok
}

fn q_node(tree: &Tree, k: Option<usize>) -> u32 {
    k.map_or(0, |k| tree.pat_spans[k].1)
}
