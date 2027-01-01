//! `explicit_auto_deref`: `&*x` as the result of a function or the value of a `let` with a type, where `&x`
//! would get there by itself. Arguments and fields are not looked at: asking for their declared types here
//! disturbs the checking of later bodies.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Stmt, Tree};
use ftl_types::ty::{Kind, Ty};

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, help, lint, parents};

static AUTO_DEREF: Lint = lint("clippy::explicit_auto_deref", Group::Complexity);

pub static RULES: &[Rule] = &[Rule { lints: &[&AUTO_DEREF], pass: Pass::Body(auto_deref) }];

fn auto_deref(cx: &mut Cx, tree: &Tree) {
    let mut up = None;
    for k in 0..tree.exprs.len() as Id {
        let (a, node) = tree.spans[k as usize];
        // The tree keeps no node for a `*` that calls `deref`: the syntax says where one was written.
        let (inner, shown) = match tree.exprs[k as usize].e {
            E::Ref(_, y) => {
                let ast = cx.ast(a);
                let n = ast.nodes[node as usize];
                if !matches!(n.kind, K::Ref | K::RefMut) || ast.nodes[n.a as usize].kind != K::Deref || ast.nodes[ast.nodes[n.a as usize].a as usize].kind == K::Deref {
                    continue;
                }
                let mut x = y;
                while let E::OverDeref(z) | E::Deref(z) = tree.exprs[x as usize].e {
                    x = z;
                }
                // Of a reference, `&mut *x` keeps it from being moved, and `&*x` is another lint.
                if x == y || !matches!(cx.kind(tree.exprs[x as usize].ty), Kind::Adt(..)) || !place(tree, x) {
                    continue;
                }
                (x, node)
            }
            _ => continue,
        };
        if help::at(cx, tree, k).is_none() || help::at(cx, tree, inner).is_none() {
            continue;
        }
        let up = up.get_or_insert_with(|| parents(tree));
        // A `*` alone is only sure where it is an argument or a field.
        let parent = up[k as usize];
        // What is unsized afterwards needs the `*`.
        if parent != Id::MAX && matches!(tree.exprs[parent as usize].e, E::Coerce(_)) {
            continue;
        }
        if wanted(cx, tree, up, k) {
            cx.emit(&AUTO_DEREF, (a, shown), "deref which would be done by auto-deref", vec![(NOWHERE, "help: try".into())]);
        }
    }
}

/// A local or a field of one, which does not go away at the end of the statement.
fn place(tree: &Tree, x: Id) -> bool {
    match tree.exprs[x as usize].e {
        E::Local(_) => true,
        E::Field(y, _) | E::Deref(y) | E::OverDeref(y) | E::Ref(_, y) => place(tree, y),
        _ => false,
    }
}

/// Whether what `k` is in says which reference it has to be.
fn wanted(cx: &Cx, tree: &Tree, up: &[Id], k: Id) -> bool {
    let reference = |cx: &Cx, t: Ty| matches!(cx.kind(t), Kind::Ref(..));
    let mut x = k;
    loop {
        if x == tree.root {
            // The result of the function; in a closure, it is taken from what is given.
            return reference(cx, tree.ret);
        }
        let p = up[x as usize];
        if p == Id::MAX {
            return false;
        }
        match &tree.exprs[p as usize].e {
            E::Coerce(_) => x = p,
            E::Ref(_, _) | E::OverDeref(_) | E::Deref(_) if tree.spans[p as usize] == tree.spans[x as usize] => x = p,
            E::Block(stmts, end) => {
                if *end == Some(x) {
                    x = p;
                    continue;
                }
                return stmts.iter().any(|s| matches!(s, Stmt::Let(pat, Some(v), _) if *v == x && tree.typed_lets.contains(pat) && reference(cx, tree.pats[*pat as usize].ty) && written_type(cx, tree, *pat)));
            }
            E::If(c, ..) if *c != x => x = p,
            E::Match(s, _) if *s != x => x = p,
            E::Return(_) => return reference(cx, tree.ret),
            _ => return false,
        }
    }
}

/// Whether the type of a `let` has no `_`.
fn written_type(cx: &Cx, tree: &Tree, p: u32) -> bool {
    let Some(&(a, node)) = tree.pat_spans.get(p as usize) else { return false };
    let ast = cx.ast(a);
    ast.nodes.iter().any(|n| {
        n.kind == K::Let && ast.list(n.a)[0] == node && ast.list(n.a)[1] != 0 && {
            let ty = help::snippet(cx, (a, ast.list(n.a)[1]));
            !ty.split(|c: char| !c.is_alphanumeric() && c != '_').any(|w| w == "_")
        }
    })
}
