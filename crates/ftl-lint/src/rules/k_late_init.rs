//! `needless_late_init`: a `let` without a value whose first use assigns it.

use ftl_syntax::Kind as K;
use ftl_types::tree::{By, E, Id, P, Stmt, Tree};
use ftl_types::ty::{self, Kind};

use crate::{Cx, Group, Lint, Pass, Rule, expr, lint};

static NEEDLESS_LATE_INIT: Lint = lint("clippy::needless_late_init", Group::Style);

pub static RULES: &[Rule] = &[Rule { lints: &[&NEEDLESS_LATE_INIT], pass: Pass::Body(late_init) }];

fn late_init(cx: &mut Cx, tree: &Tree) {
    let walk = expr::walk(cx, tree);
    let mut said = std::collections::HashSet::new();
    for &b in &walk.order {
        let E::Block(ref stmts, end) = tree.exprs[b as usize].e else { continue };
        for (k, s) in stmts.iter().enumerate() {
            let Stmt::Let(p, None, None) = *s else { continue };
            let P::Bind(local, By::Value, None) = tree.pats[p as usize].p else { continue };
            let (a, n) = tree.pat_spans[p as usize];
            if n == 0 || cx.from_macro(a) || crate::syntax::snippet(cx.low.c.r.s, a, n).starts_with("mut ") {
                continue;
            }
            // A value that is destroyed is not moved over another one that is.
            let ordered = expr::has_drop(cx, tree.pats[p as usize].ty, 0);
            let mut used = None;
            for s in &stmts[k + 1..] {
                match *s {
                    Stmt::Let(q, v, other) => {
                        if ordered && expr::has_drop(cx, tree.pats[q as usize].ty, 0) || v.iter().chain(other.iter()).any(|&y| expr::uses(cx, tree, y, local)) {
                            break;
                        }
                    }
                    Stmt::Expr(y) if expr::uses(cx, tree, y, local) => {
                        used = Some(y);
                        break;
                    }
                    _ => {}
                }
            }
            // The end of the block, if no statement uses it.
            if used.is_none() && !stmts[k + 1..].iter().any(|s| matches!(*s, Stmt::Let(_, Some(v), _) if expr::uses(cx, tree, v, local))) {
                used = end.filter(|&y| expr::uses(cx, tree, y, local));
            }
            let Some(u) = used else { continue };
            let Some(group) = late(cx, tree, u, local) else { continue };
            if group.len() == 1 {
                cx.emit(&NEEDLESS_LATE_INIT, (a, n), "unneeded late initialization", vec![]);
            } else if group.iter().all(|&v| stmts.iter().any(|s| bare(tree, s, v))) && said.insert(u) {
                cx.emit(&NEEDLESS_LATE_INIT, tree.spans[u as usize], "unneeded late initialization", vec![]);
            }
        }
    }
}

/// `let local;`, without a type, so that a tuple of them reads well.
fn bare(tree: &Tree, s: &Stmt, local: u32) -> bool {
    matches!(*s, Stmt::Let(p, None, None) if !tree.typed_lets.contains(&p) && matches!(tree.pats[p as usize].p, P::Bind(v, By::Value, None) if v == local))
}

/// `local = value`, as written.
fn assigns(cx: &Cx, tree: &Tree, x: Id, local: u32) -> bool {
    let E::Assign(l, _) = tree.exprs[x as usize].e else { return false };
    expr::written(cx, tree, x) && expr::written(cx, tree, l) && matches!(tree.exprs[l as usize].e, E::Local(v) if v == local)
}

/// The locals that the assignments at the end of a branch give a value, the last one first. One that a later
/// assignment reads or assigns too ends the group.
fn branch(cx: &Cx, tree: &Tree, x: Id) -> Vec<u32> {
    let target = |y: Id| match tree.exprs[y as usize].e {
        E::Assign(l, r) if expr::written(cx, tree, y) && expr::written(cx, tree, l) => match tree.exprs[l as usize].e {
            E::Local(v) => Some((v, r)),
            _ => None,
        },
        _ => None,
    };
    match tree.exprs[x as usize].e {
        E::Assign(..) => target(x).map(|t| t.0).into_iter().collect(),
        E::Block(_, Some(end)) => target(end).map(|t| t.0).into_iter().collect(),
        E::Block(ref stmts, None) => {
            let (mut out, mut read): (Vec<u32>, Vec<Id>) = (vec![], vec![]);
            for s in stmts.iter().rev() {
                let Stmt::Expr(y) = *s else { break };
                let Some((v, r)) = target(y) else { break };
                if out.contains(&v) || read.iter().any(|&r| expr::uses(cx, tree, r, v)) {
                    break;
                }
                out.push(v);
                read.push(r);
            }
            out
        }
        _ => vec![],
    }
}

/// The locals that the use gives a value, if all of it is only that.
fn late(cx: &mut Cx, tree: &Tree, u: Id, local: u32) -> Option<Vec<u32>> {
    if assigns(cx, tree, u, local) {
        return Some(vec![local]);
    }
    if !expr::written(cx, tree, u) {
        return None;
    }
    let branches = match tree.exprs[u as usize].e {
        E::If(..) if expr::node(cx, tree, u) == K::If => {
            let mut out = vec![];
            let mut x = u;
            while let E::If(cond, then, other) = tree.exprs[x as usize].e {
                if expr::subtree(cx, tree, cond).into_iter().any(|y| matches!(tree.exprs[y as usize].e, E::Let(..))) {
                    return None;
                }
                out.push(then);
                x = other?;
            }
            out.push(x);
            out
        }
        E::Match(_, ref arms) if expr::node(cx, tree, u) == K::Match => arms.iter().map(|a| a.2).collect(),
        _ => return None,
    };
    let mut group: Option<Vec<u32>> = None;
    for x in branches {
        let t = tree.exprs[x as usize].ty;
        if matches!(tree.exprs[expr::peel_blocks(tree, x) as usize].e, E::Never(_)) || matches!(tree.exprs[x as usize].e, E::Never(_)) || matches!(cx.kind(t), Kind::Never) {
            continue;
        }
        let here = branch(cx, tree, x);
        if t != ty::UNIT || here.is_empty() || group.as_ref().is_some_and(|g| *g != here) {
            return None;
        }
        group = Some(here);
    }
    group.filter(|g| g.contains(&local))
}
