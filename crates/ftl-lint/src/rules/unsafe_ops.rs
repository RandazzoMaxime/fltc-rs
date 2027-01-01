//! `unsafe` blocks with more than one operation that needs them.

use std::collections::{HashMap, HashSet};

use ftl_syntax::{Ast, Kind as K};
use ftl_syntax::parse::qual;
use ftl_types::tree::{E, Tree};
use ftl_types::ty::Kind;

use crate::{At, Cx, Group, Lint, NOWHERE, Pass, Rule, attrs, exprs, lint, syntax};

static OPS: Lint = lint("clippy::multiple_unsafe_ops_per_block", Group::Restriction);

pub static RULES: &[Rule] = &[Rule { lints: &[&OPS], pass: Pass::Body(multiple) }];

/// Whether calling the function needs `unsafe`.
fn unsafe_fn(cx: &Cx, d: u32) -> bool {
    let def = cx.def(d);
    if def.kind != K::Fn {
        return false;
    }
    let words = cx.parts(d)[5];
    let foreign = cx.low.c.r.extern_blocks.iter().any(|b| (b.0..b.1).contains(&d));
    words & qual::UNSAFE != 0 || foreign && words & qual::SAFE == 0
}

/// The nodes of a place that is written to or borrowed raw, which are not accessed: the fields, and what
/// they are fields of as long as nothing is dereferenced on the way.
pub fn places(ast: &Ast, a: u32, x: u32, derefs: &HashSet<(u32, u32)>, free: &mut HashSet<u32>) {
    let mut at = attrs::unwrap(ast, x);
    while ast.nodes[at as usize].kind == K::FieldOf {
        free.insert(at);
        at = attrs::unwrap(ast, ast.nodes[at as usize].a);
        if derefs.contains(&(a, at)) {
            return;
        }
    }
    free.insert(at);
}

const STATIC: &str = "access of a mutable static occurs here";

/// What each node of the body does that is unsafe, and the nodes that an overloaded `*` is at.
pub fn ops_of(cx: &Cx, tree: &Tree) -> (HashMap<At, &'static str>, HashSet<At>) {
    let mut ops: HashMap<(u32, u32), &'static str> = HashMap::new();
    // `&raw const *pointer` reads nothing.
    let pointees: HashSet<u32> = tree.exprs.iter().filter_map(|x| if let E::Raw(_, to) = x.e { Some(to) } else { None }).collect();
    for (k, x) in tree.exprs.iter().enumerate() {
        let at = tree.spans[k];
        if cx.from_macro(at.0) {
            continue;
        }
        let what = match &x.e {
            E::Deref(p) if !pointees.contains(&(k as u32)) && matches!(cx.kind(tree.exprs[*p as usize].ty), Kind::Ptr(..)) => "raw pointer dereference occurs here",
            E::Field(of, _) if matches!(cx.kind(tree.exprs[*of as usize].ty), Kind::Adt(d, _) if cx.def(d).kind == K::Union) => "union field access occurs here",
            E::Static(d) if cx.parts(*d)[3] != 0 => STATIC,
            E::Asm(asm, _) if !asm.naked => "inline assembly used here",
            E::Call(f, _) | E::CallTrait(_, f, _) => match cx.kind(tree.exprs[*f as usize].ty) {
                Kind::FnDef(d, _) if unsafe_fn(cx, d) => "unsafe function call occurs here",
                _ => continue,
            },
            _ => continue,
        };
        ops.insert(at, what);
    }
    let derefs: HashSet<(u32, u32)> = tree.exprs.iter().zip(&tree.spans).filter(|(e, _)| matches!(e.e, E::OverDeref(_))).map(|p| *p.1).collect();
    (ops, derefs)
}

fn multiple(cx: &mut Cx, tree: &Tree) {
    if cx.derived(cx.def(cx.d).ast) || tree.spans.len() != tree.exprs.len() {
        return;
    }
    let mut blocks = vec![];
    for (a, x) in exprs::own_nodes(cx) {
        let n = cx.ast(a).nodes[x as usize];
        if n.kind == K::Block && n.b != 0 && cx.text_or(a, n.b) == "unsafe" {
            blocks.push((a, x, n.b));
        }
    }
    if blocks.is_empty() {
        return;
    }
    let (ops, derefs) = ops_of(cx, tree);
    for (a, x, keyword) in blocks {
        let ast = cx.ast(a);
        let mut found = vec![];
        // Writing to a field of a union, and taking the address of a place, are no access.
        let mut free = HashSet::new();
        syntax::walk(ast, x, &mut |y| {
            let n = ast.nodes[y as usize];
            if y != x && n.kind == K::Block && n.b != 0 && cx.text_or(a, n.b) == "unsafe" {
                return false;
            }
            match n.kind {
                K::RawConst | K::RawMut => places(ast, a, n.a, &derefs, &mut free),
                K::Assign if ast.nodes[n.a as usize].kind == K::FieldOf => places(ast, a, n.a, &derefs, &mut free),
                _ => {}
            }
            if let Some(&what) = ops.get(&(a, y))
                && !free.contains(&y)
            {
                found.push(what);
            }
            if matches!(n.kind, K::Assign | K::AssignOp) && ops.get(&(a, n.a)) == Some(&STATIC) {
                free.insert(n.a);
                found.push("modification of a mutable static occurs here");
            }
            true
        });
        if found.len() > 1 {
            let text = format!("this `unsafe` block contains {} unsafe operations, expected only one", found.len());
            let notes = found.iter().map(|w| (NOWHERE, format!("note: {w}"))).collect();
            let at = (u32::MAX, cx.low.c.r.s.token_at(a, keyword));
            cx.emit_shown(&OPS, (a, x), at, text, notes);
        }
    }
}
