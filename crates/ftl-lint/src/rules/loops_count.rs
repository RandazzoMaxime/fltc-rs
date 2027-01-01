//! `for` loops that a counter, a repeated item or a search make.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, P, Pid, Stmt, Tree};
use ftl_types::ty::Kind;

use crate::expr::{self, ty, written};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint, syntax};

static COUNTER: Lint = lint("clippy::explicit_counter_loop", Group::Complexity);
static SAME_ITEM: Lint = lint("clippy::same_item_push", Group::Style);
static FIND: Lint = lint("clippy::manual_find", Group::Complexity);

pub static RULES: &[Rule] = &[Rule { lints: &[&COUNTER, &SAME_ITEM, &FIND], pass: Pass::Body(loops) }];

fn loops(cx: &mut Cx, tree: &Tree) {
    let walk = expr::walk(cx, tree);
    for &k in &walk.order {
        if let E::For(_, pattern, it, _, body) = tree.exprs[k as usize].e {
            let (a, node) = expr::at(tree, k);
            if written(cx, tree, k) && cx.ast(a).nodes[node as usize].kind == K::For && written(cx, tree, body) {
                counter(cx, tree, &walk, k, it, body);
                same_item(cx, tree, pattern, body);
                find(cx, tree, &walk, k, pattern, body);
            }
        }
    }
}

/// The body of the function or the block that a loop is a statement of.
fn around(tree: &Tree, walk: &expr::Walk, k: Id) -> Option<Id> {
    let mut x = k;
    while let Some(p) = walk.parent(x) {
        if let E::Block(..) = tree.exprs[p as usize].e {
            return Some(p);
        }
        x = p;
    }
    None
}

/// `let mut i = 0; for x in v { ..; i += 1; }`
fn counter(cx: &mut Cx, tree: &Tree, walk: &expr::Walk, k: Id, it: Id, body: Id) {
    // Those that are added one to once in each round: directly in the body, and nowhere else changed.
    let E::Block(ref stmts, end) = tree.exprs[body as usize].e else { return };
    let top: Vec<Id> = stmts.iter().filter_map(|s| match *s { Stmt::Expr(y) => Some(y), _ => None }).chain(end).collect();
    let inside = expr::subtree(cx, tree, body);
    let continues = |x: Id| matches!(tree.exprs[x as usize].e, E::Continue(_));
    let mut found: Vec<u32> = vec![];
    for (position, &x) in top.iter().enumerate() {
        let Some((K::Add, left, right)) = expr::assign_op(cx, tree, x) else { continue };
        let E::Local(local) = tree.exprs[left as usize].e else { continue };
        if expr::written_int(cx, tree, right) != Some(1) || expr::node(cx, tree, right) != K::Literal {
            continue;
        }
        // Nothing may skip it.
        let start = inside.iter().position(|&y| y == x).unwrap_or(0);
        if inside[..start].iter().any(|&y| continues(y)) {
            continue;
        }
        let _ = position;
        let end_of = start + expr::subtree(cx, tree, x).len();
        if inside[end_of..].iter().any(|&y| matches!(tree.exprs[y as usize].e, E::Local(l) if l == local)) {
            continue;
        }
        let changed = inside.iter().filter(|&&y| {
            matches!(tree.exprs[y as usize].e, E::Assign(a, _) | E::AssignOp(_, a, _) | E::Ref(true, a) if expr::root_local(tree, a) == Some(local))
        });
        // The sum of another type is a call, with a reference to change.
        let limit = if matches!(tree.exprs[x as usize].e, E::AssignOp(..)) { 1 } else { 2 };
        if changed.count() <= limit {
            found.push(local);
        }
    }
    let Some(block) = around(tree, walk, k) else { return };
    let all = expr::subtree(cx, tree, block);
    let Some(here) = all.iter().position(|&x| x == k) else { return };
    let len = expr::subtree(cx, tree, k).len();
    for local in found {
        let E::Block(ref outer, _) = tree.exprs[block as usize].e else { return };
        // Declared with a number in the same block, before the loop.
        let declared = outer.iter().find_map(|s| match *s {
            Stmt::Let(p, Some(v), _) if matches!(tree.pats[p as usize].p, P::Bind(l, ..) if l == local) => Some(v),
            _ => None,
        });
        let Some(initial) = declared else { continue };
        if !expr::is_integer(cx, ty(tree, initial)) {
            continue;
        }
        // Not used after the loop, and not changed or in a loop before it.
        let after = all[here + len..].iter().any(|&x| matches!(tree.exprs[x as usize].e, E::Local(l) if l == local));
        let before = all[..here].iter().any(|&x| match tree.exprs[x as usize].e {
            E::Assign(a, _) | E::AssignOp(_, a, _) | E::Ref(true, a) => expr::root_local(tree, a) == Some(local),
            E::Loop(..) | E::While(..) | E::For(..) => expr::uses(cx, tree, x, local),
            _ => false,
        });
        if after || before {
            continue;
        }
        let (a, node) = tree.pat_spans[local_pattern(tree, local).unwrap_or(0) as usize];
        let name = syntax::snippet(cx.low.c.r.s, a, node).trim_start_matches("mut ").to_string();
        let _ = it;
        cx.emit(&COUNTER, expr::at(tree, k), format!("the variable `{name}` is used as a loop counter"), vec![]);
    }
}

fn local_pattern(tree: &Tree, local: u32) -> Option<Pid> {
    (0..tree.pats.len() as Pid).find(|&p| matches!(tree.pats[p as usize].p, P::Bind(l, ..) if l == local))
}

/// `for _ in a..b { v.push(x); }`
fn same_item(cx: &mut Cx, tree: &Tree, pattern: Pid, body: Id) {
    if !matches!(tree.pats[pattern as usize].p, P::Wild) {
        return;
    }
    // One push, and nothing that may make it differ.
    let mut pushes = vec![];
    let mut used = vec![];
    let mut left = vec![body];
    while let Some(x) = left.pop() {
        match tree.exprs[x as usize].e {
            E::Loop(..) | E::While(..) | E::For(..) | E::Match(..) | E::If(..) => return,
            E::Block(ref stmts, end) => {
                for s in stmts {
                    if let Stmt::Expr(y) = *s { match tree.exprs[y as usize].e {
                        E::Call(_, ref args) if args.len() == 2 && expr::call_of(cx, tree, y, "Vec", "push", 1).is_some() => pushes.push((args[0], args[1])),
                        _ => left.push(y),
                    } }
                }
                left.extend(end);
            }
            E::Local(l) => used.push(l),
            _ => expr::each_child(cx, tree, x, &mut |y| left.push(y)),
        }
    }
    let &[(vec, item)] = &pushes[..] else { return };
    let vec = expr::unadjusted(tree, vec);
    let E::Local(local) = tree.exprs[vec as usize].e else { return };
    if used.contains(&local) || !written(cx, tree, vec) {
        return;
    }
    let item = expr::unadjusted(tree, item);
    let constant = |cx: &Cx, x: Id| expr::node(cx, tree, x) == K::Literal || matches!(tree.exprs[x as usize].e, E::Const(..));
    let same = constant(cx, item)
        || match tree.exprs[item as usize].e {
            E::Local(l) => expr::let_of(tree, l).is_some_and(|(p, v)| {
                let (a, n) = tree.pat_spans[p as usize];
                let tok = cx.ast(a).nodes[n as usize].tok;
                let mutable = tok > 0 && cx.text_or(a, tok - 1) == "mut";
                !mutable && v.is_some_and(|v| constant(cx, v))
            }),
            _ => false,
        };
    let clone = cx.low.c.lang.clone;
    if !same || cx.low.c.has_trait(clone, &[ty(tree, item)]) != ftl_types::infer::Tri::Yes {
        return;
    }
    let (v, i) = (expr::snippet(cx, tree, vec), expr::snippet(cx, tree, item));
    let second = if cx.msrv_is(1, 82) { format!("`{v}.extend(std::iter::repeat_n({i}, SIZE))`") } else { format!("`{v}.resize(NEW_SIZE, {i})`") };
    let notes = vec![(NOWHERE, format!("help: consider using `vec![{i};SIZE]`")), (NOWHERE, format!("help: or {second}"))];
    cx.emit(&SAME_ITEM, expr::at(tree, vec), "it looks like the same item is being pushed into this `Vec`", notes);
}

/// `for x in v { if c { return Some(x); } } None`
fn find(cx: &mut Cx, tree: &Tree, walk: &expr::Walk, k: Id, pattern: Pid, body: Id) {
    // One binding that is not changed.
    let bindings = bound(tree, pattern);
    let Some(&binding) = bindings.last() else { return };
    let mutable = (0..tree.pats.len() as Pid).any(|p| {
        matches!(tree.pats[p as usize].p, P::Bind(l, ..) if l == binding) && {
            let (a, n) = tree.pat_spans[p as usize];
            let tok = cx.ast(a).nodes[n as usize].tok;
            tok > 0 && cx.text_or(a, tok - 1) == "mut"
        }
    });
    if bindings.len() != 1 || mutable {
        return;
    }
    let one = |x: Id| match tree.exprs[x as usize].e {
        E::Block(ref stmts, None) if stmts.len() == 1 => match stmts[0] {
            Stmt::Expr(y) => Some(y),
            _ => None,
        },
        E::Block(ref stmts, Some(y)) if stmts.is_empty() => Some(y),
        _ => None,
    };
    let body = expr::unadjusted(tree, body);
    let Some(inner) = one(body) else { return };
    let E::If(condition, then, None) = tree.exprs[inner as usize].e else { return };
    if matches!(tree.exprs[condition as usize].e, E::Let(..)) {
        return;
    }
    let Some(returns) = one(expr::unadjusted(tree, then)) else { return };
    let E::Return(Some(value)) = tree.exprs[expr::unadjusted(tree, returns) as usize].e else { return };
    let E::Adt(variant, ref fields, _) = tree.exprs[value as usize].e else {
        let E::Call(f, ref args) = tree.exprs[value as usize].e else { return };
        let Some(d) = cx.called(tree, f) else { return };
        if cx.name(d) != "Some" || args.len() != 1 {
            return;
        }
        return find_end(cx, tree, walk, k, binding, condition, args[0]);
    };
    if cx.name(variant) == "Some" && fields.len() == 1 {
        let inner = fields[0].1;
        find_end(cx, tree, walk, k, binding, condition, inner);
    }
}

fn find_end(cx: &mut Cx, tree: &Tree, walk: &expr::Walk, k: Id, binding: u32, condition: Id, returned: Id) {
    if !matches!(tree.exprs[expr::unadjusted(tree, returned) as usize].e, E::Local(l) if l == binding) {
        return;
    }
    if expr::subtree(cx, tree, condition).into_iter().any(|x| matches!(tree.exprs[x as usize].e, E::Return(_) | E::Break(..) | E::Continue(_) | E::Try(..))) {
        return;
    }
    // The loop is the last statement of the body of the function, and `None` comes after it.
    let Some(block) = walk.parent(k).map(|p| if matches!(tree.exprs[p as usize].e, E::Block(..)) { p } else { walk.parent(p).unwrap_or(p) }) else { return };
    if block != tree.root {
        return;
    }
    let E::Block(ref stmts, end) = tree.exprs[block as usize].e else { return };
    let is_none = |cx: &mut Cx, x: Id| match tree.exprs[expr::unadjusted(tree, x) as usize].e {
        E::Adt(d, ref f, _) => cx.name(d) == "None" && f.is_empty(),
        E::Fn => matches!(cx.kind(ty(tree, x)), Kind::FnDef(d, _) if cx.name(d) == "None"),
        _ => false,
    };
    let is_loop = |x: Id| expr::unadjusted(tree, x) == k;
    let none_after = match (stmts.last(), end) {
        (Some(&Stmt::Expr(l)), Some(e)) if is_loop(l) => is_none(cx, e),
        (Some(&Stmt::Expr(r)), None) if stmts.len() >= 2 => {
            let loop_before = matches!(stmts[stmts.len() - 2], Stmt::Expr(l) if is_loop(l));
            loop_before && matches!(tree.exprs[r as usize].e, E::Return(Some(v)) if is_none(cx, v))
        }
        _ => false,
    };
    if none_after {
        cx.emit(&FIND, expr::at(tree, k), "manual implementation of `Iterator::find`", vec![]);
    }
}

/// The locals that a pattern binds by value.
fn bound(tree: &Tree, p: Pid) -> Vec<u32> {
    let mut out = vec![];
    let mut left = vec![p];
    while let Some(p) = left.pop() {
        match &tree.pats[p as usize].p {
            P::Bind(l, _, sub) => {
                out.push(*l);
                left.extend(sub);
            }
            P::Adt(_, l) | P::Tuple(l) => left.extend(l.iter().map(|x| x.1)),
            P::Deref(q) => left.push(*q),
            P::Or(l) => left.extend(l),
            P::Slice(a, m, b) => left.extend(a.iter().chain(m).chain(b)),
            _ => {}
        }
    }
    out
}
