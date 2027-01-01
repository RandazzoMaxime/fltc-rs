//! `ptr_arg`: `&Vec<T>` where `&[T]` would take more.

use ftl_syntax::Kind as K;
use ftl_syntax::parse::qual;
use ftl_types::tree::{E, Id, P, Stmt, Tree};
use ftl_types::ty::Kind;

use super::bcommon::tokens;
use crate::{Cx, Group, Lint, Pass, Rule, lint, parents};

static PTR_ARG: Lint = lint("clippy::ptr_arg", Group::Style);

pub static RULES: &[Rule] = &[Rule { lints: &[&PTR_ARG], pass: Pass::Body(ptr_arg) }];

/// Whether all that is done with the parameter can be done with the slice.
fn as_slice(cx: &mut Cx, tree: &Tree, up: &[Id], local: u32) -> bool {
    (0..tree.exprs.len() as Id).all(|k| {
        match tree.exprs[k as usize].e {
            E::Local(l) if l == local => {}
            // A use in a closure has no parent here, and says no below.
            _ => return true,
        }
        let mut x = k;
        let mut steps = 0;
        loop {
            let p = up[x as usize];
            if p == Id::MAX {
                return false;
            }
            match tree.exprs[p as usize].e {
                // To the slice by the step that was not written, or to a place in it.
                E::OverDeref(_) if steps > 0 => return true,
                E::OverIndex(a, _) | E::Index(a, _) if a == x => return true,
                E::Deref(_) | E::Ref(false, _) | E::Ref(true, _) => {
                    steps += 1;
                    x = p;
                }
                E::Call(f, ref args) => {
                    let name = cx.called(tree, f).map_or("", |d| cx.name(d));
                    return args.first() == Some(&x) && matches!(name, "len" | "is_empty" | "clone");
                }
                E::Block(ref stmts, _) => return stmts.iter().any(|s| matches!(s, Stmt::Expr(y) if *y == x)),
                _ => return false,
            }
        }
    })
}

fn ptr_arg(cx: &mut Cx, tree: &Tree) {
    let def = cx.def(cx.d);
    if def.kind != K::Fn || def.node == 0 || cx.from_macro(def.ast) {
        return;
    }
    let parent = cx.def(def.parent);
    if parent.kind == K::Trait || parent.kind == K::Impl && cx.parts(def.parent)[1] != 0 {
        return;
    }
    let parts = cx.parts(cx.d);
    let ast = cx.ast(def.ast);
    if parts[5] & qual::EXTERN != 0 || parts[2] == 0 {
        return;
    }
    // What comes back may borrow from what goes in.
    if parts[3] != 0 && tokens(cx, def.ast, parts[3]).iter().any(|t| t.0 == b'&' || t.1.starts_with('\'')) {
        return;
    }
    let mut up = None;
    for &param in ast.list(parts[2]) {
        let n = ast.nodes[param as usize];
        if n.kind != K::Param || cx.low.c.r.strip(def.ast, param).is_none() {
            continue;
        }
        let ty = ast.nodes[n.b as usize];
        if !matches!(ty.kind, K::Ref | K::RefMut) || ty.b != 0 || !matches!(ast.nodes[n.a as usize].kind, K::Path | K::Bind) {
            continue;
        }
        let written = ast.nodes[ty.a as usize];
        if written.kind != K::Path {
            continue;
        }
        let Some(k) = tree.params.iter().position(|&(p, _)| tree.pat_spans[p as usize] == (def.ast, n.a)) else { continue };
        let (pat, whole) = tree.params[k];
        let P::Bind(local, _, None) = tree.pats[pat as usize].p else { continue };
        let Kind::Ref(mutable, owned) = cx.kind(whole) else { continue };
        let (name, slice) = match cx.adt(owned) {
            Some(("Vec", "alloc")) => ("Vec", "[_]"),
            Some(("String", "alloc")) => ("String", "str"),
            Some(("PathBuf", "std")) => ("PathBuf", "Path"),
            Some(("OsString", "std")) => ("OsString", "OsStr"),
            _ => continue,
        };
        // An alias keeps its name.
        if !tokens(cx, def.ast, ty.a).iter().any(|t| t.1 == name) {
            continue;
        }
        let first = tokens(cx, def.ast, n.a);
        if first.len() != 1 || first[0].1.starts_with('_') {
            continue;
        }
        let up = up.get_or_insert_with(|| parents(tree));
        // The one that may change the text or the path in place is rarely meant otherwise.
        if mutable && name != "Vec" || !as_slice(cx, tree, up, local) {
            continue;
        }
        let m = if mutable { "mut " } else { "" };
        let text = format!("writing `&{m}{name}` instead of `&{m}{slice}` involves a new object where a slice will do");
        cx.emit(&PTR_ARG, (def.ast, n.b), text, vec![]);
    }
}
