//! What a value says before the program runs, and locks that are asked for more than is used.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};

use crate::rules::mutil::*;
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint, parents};

static CONST_EMPTY: Lint = lint("clippy::const_is_empty", Group::Suspicious);
static WRITE_LOCK: Lint = lint("clippy::readonly_write_lock", Group::Perf);

pub static RULES: &[Rule] = &[Rule { lints: &[&CONST_EMPTY, &WRITE_LOCK], pass: Pass::Body(values) }];

fn values(cx: &mut Cx, tree: &Tree) {
    for k in 0..tree.exprs.len() as Id {
        let Some(m) = mcall(cx, tree, k) else { continue };
        if !m.std {
            continue;
        }
        match (m.of, m.name, m.args.len()) {
            ("str" | "slice" | "array", "is_empty", 0) => const_is_empty(cx, tree, &m),
            ("RwLock", "write", 0) => write_lock(cx, tree, &m),
            _ => {}
        }
    }
}

fn const_is_empty<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let init = strip(tree, or_init(cx, tree, m.recv));
    // What `cfg` picks is not the same everywhere.
    let (a, node) = tree.spans[init as usize];
    // Nor in a `const` block, where it is often asserted on purpose.
    let up = parents(tree);
    let mut x = m.k;
    while x != Id::MAX && !matches!(tree.exprs[x as usize].e, E::Ahead(_)) {
        x = up[x as usize];
    }
    if x != Id::MAX || in_macro(cx, tree, init) || under_cfg(cx, a, node) {
        return;
    }
    let empty = match tree.exprs[init as usize].e {
        E::Const(d, _) if cx.def(d).krate == cx.krate() && cx.def(d).kind == K::Const => {
            let of = cx.low.c.tree(d);
            literal_is_empty(&of, strip(&of, of.root))
        }
        _ => literal_is_empty(tree, init),
    };
    let Some(empty) = empty else { return };
    cx.emit(&CONST_EMPTY, m.at, format!("this expression always evaluates to {empty}"), vec![]);
}

/// Whether a statement with `cfg` is what holds the node.
fn under_cfg(cx: &Cx, a: u32, node: u32) -> bool {
    let def = cx.def(cx.d);
    let ast = cx.ast(a);
    let mut found = false;
    if def.ast == a && def.node != 0 {
        crate::syntax::walk(ast, def.node, &mut |x| {
            let n = ast.nodes[x as usize];
            if n.kind == K::With && ast.list(n.a).iter().any(|&l| crate::syntax::snippet(cx.low.c.r.s, a, l).contains("cfg")) {
                crate::syntax::walk(ast, n.b, &mut |y| {
                    found |= y == node;
                    true
                });
            }
            true
        });
    }
    found
}

fn literal_is_empty(tree: &Tree, x: Id) -> Option<bool> {
    match tree.exprs[peel_block(tree, x) as usize].e {
        E::Str(ref s) | E::Bytes(ref s) => Some(s.is_empty()),
        E::Array(ref l) => Some(l.is_empty()),
        _ => None,
    }
}

/// `let g = lock.write().unwrap();` of which nothing is changed.
fn write_lock<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let up = parents(tree);
    let unwrap = up[m.k as usize];
    if unwrap == Id::MAX || !mcall_any(cx, tree, unwrap).is_some_and(|u| u.std && matches!(u.name, "unwrap" | "expect")) {
        return;
    }
    let local = tree.exprs.iter().find_map(|y| {
        let E::Block(ref stmts, _) = y.e else { return None };
        stmts.iter().find_map(|s| match *s {
            ftl_types::tree::Stmt::Let(p, Some(v), None) if v == unwrap => Some((p, pat_local(tree, p)?)),
            _ => None,
        })
    });
    let Some((pat, local)) = local else { return };
    let (a, node) = tree.pat_spans[pat as usize];
    if cx.text_or(a, cx.ast(a).nodes[node as usize].tok).starts_with('_') {
        return;
    }
    // Every use borrows it without `mut`.
    let read_only = tree.exprs.iter().enumerate().all(|(x, e)| match e.e {
        E::Local(l) if l == local => {
            let p = up[x];
            p != Id::MAX
                && match tree.exprs[p as usize].e {
                    E::Ref(false, _) => true,
                    // `*g`, which may be `deref_mut`.
                    E::OverDeref(_) => !written_to(tree, &up, p),
                    _ => false,
                }
        }
        _ => true,
    });
    // A closure may do anything with it.
    let captured = tree.exprs.iter().any(|e| matches!(e.e, E::Closure(n) if uses_local(cx, tree, cx.low.c.closures[n as usize].body, local)));
    if !read_only || captured {
        return;
    }
    let help = format!("help: consider using a read lock instead: `{}.read()`", text(cx, tree, m.recv));
    cx.emit(&WRITE_LOCK, m.at, "this write lock is used only for reading", vec![(NOWHERE, help)]);
}

/// Whether the place is assigned or borrowed to change.
fn written_to(tree: &Tree, up: &[Id], mut x: Id) -> bool {
    loop {
        let p = up[x as usize];
        if p == Id::MAX {
            return false;
        }
        match tree.exprs[p as usize].e {
            E::Ref(true, _) | E::Raw(true, _) => return true,
            E::Assign(a, _) | E::AssignOp(_, a, _) => return a == x,
            E::Field(..) | E::Index(..) | E::OverIndex(..) | E::Deref(_) | E::OverDeref(_) => x = p,
            _ => return false,
        }
    }
}
