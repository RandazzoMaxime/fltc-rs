//! Loops whose body is run once at most.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Stmt, Tree};
use ftl_types::ty;

use crate::expr::{self, written};
use crate::{Cx, Group, Lint, MethodOf, Pass, Rule, lint, syntax};

static NEVER_LOOP: Lint = lint("clippy::never_loop", Group::Correctness);

pub static RULES: &[Rule] = &[Rule { lints: &[&NEVER_LOOP], pass: Pass::Body(never_loop) }];

#[derive(Clone, Copy, PartialEq)]
enum Ends {
    /// Something goes on with the loop that is looked at.
    Continues,
    /// What follows is not reached.
    Leaves,
    Normal,
}

impl Ends {
    fn then(self, next: impl FnOnce() -> Ends) -> Ends {
        if self == Ends::Normal { next() } else { self }
    }
    /// One of the two is run.
    fn or(self, other: Ends) -> Ends {
        match (self, other) {
            (Ends::Continues, _) | (_, Ends::Continues) => Ends::Continues,
            (Ends::Normal, _) | (_, Ends::Normal) => Ends::Normal,
            _ => Ends::Leaves,
        }
    }
}

struct Flow<'t> {
    tree: &'t Tree,
    main: u32,
    /// The labeled blocks around, and whether something breaks out of them.
    blocks: Vec<(u32, bool)>,
}

/// Whether the macro that wrote the expression is `todo!`, which may stand for anything.
fn from_todo(cx: &Cx, tree: &Tree, x: Id) -> bool {
    let (mut a, _) = expr::at(tree, x);
    // What `todo!` expands to is macros again.
    for _ in 0..8 {
        if !cx.from_macro(a) {
            break;
        }
        let Some(&(b, y)) = cx.low.c.r.s.outside.get(&a) else { break };
        if syntax::snippet(cx.low.c.r.s, b, y).starts_with("todo!") {
            return true;
        }
        a = b;
    }
    false
}

fn all(cx: &mut Cx, f: &mut Flow, list: &[Id]) -> Ends {
    for &x in list {
        let e = ends(cx, f, x);
        if e != Ends::Normal {
            return e;
        }
    }
    Ends::Normal
}

fn ends(cx: &mut Cx, f: &mut Flow, x: Id) -> Ends {
    let tree = f.tree;
    let result = match tree.exprs[x as usize].e {
        E::Continue(l) => {
            if l == f.main {
                Ends::Continues
            } else {
                Ends::Leaves
            }
        }
        E::Break(l, value) => value.map_or(Ends::Normal, |v| ends(cx, f, v)).then(|| {
            f.blocks.iter_mut().filter(|b| b.0 == l).for_each(|b| b.1 = true);
            Ends::Leaves
        }),
        E::Return(value) => value.map_or(Ends::Normal, |v| ends(cx, f, v)).then(|| Ends::Leaves),
        E::Block(ref stmts, end) => {
            let mut out = Ends::Normal;
            for s in stmts {
                out = match *s {
                    Stmt::Expr(y) | Stmt::Super(_, Some(y)) => ends(cx, f, y),
                    Stmt::Let(_, value, other) => {
                        let value = value.map_or(Ends::Normal, |v| ends(cx, f, v));
                        match other {
                            Some(o) if value == Ends::Normal => {
                                if ends(cx, f, o) == Ends::Continues { Ends::Continues } else { Ends::Normal }
                            }
                            _ => value,
                        }
                    }
                    _ => Ends::Normal,
                };
                if out != Ends::Normal {
                    break;
                }
            }
            out.then(|| end.map_or(Ends::Normal, |y| ends(cx, f, y)))
        }
        E::Labeled(l, y) => {
            f.blocks.push((l, false));
            let out = ends(cx, f, y);
            let jumped = f.blocks.pop().is_some_and(|b| b.1);
            if out == Ends::Leaves && jumped { Ends::Normal } else { out }
        }
        E::Loop(_, body) => match ends(cx, f, body) {
            Ends::Continues => Ends::Continues,
            _ => Ends::Normal,
        },
        E::While(_, a, b) => ends(cx, f, a).then(|| match ends(cx, f, b) {
            Ends::Continues => Ends::Continues,
            _ => Ends::Normal,
        }),
        E::For(_, _, it, _, body) => ends(cx, f, it).then(|| match ends(cx, f, body) {
            Ends::Continues => Ends::Continues,
            _ => Ends::Normal,
        }),
        E::If(c, a, b) => ends(cx, f, c).then(|| {
            let a = ends(cx, f, a);
            let b = b.map_or(Ends::Normal, |b| ends(cx, f, b));
            a.or(b)
        }),
        E::Match(y, ref arms) => ends(cx, f, y).then(|| {
            let mut out = Ends::Leaves;
            for a in arms.iter() {
                out = out.or(ends(cx, f, a.2));
            }
            out
        }),
        E::And(a, _) | E::Or(a, _) => ends(cx, f, a),
        E::Closure(_) => Ends::Normal,
        _ => {
            let mut below = vec![];
            expr::each_child(cx, tree, x, &mut |y| below.push(y));
            all(cx, f, &below)
        }
    };
    // A `?` in a `try` block leaves only that, so what follows the block is reached.
    let (a, n) = expr::at(tree, x);
    let node = cx.ast(a).nodes[n as usize];
    let result = if result == Ends::Leaves && node.kind == K::Block && node.b != 0 && cx.text_or(a, node.b) == "try" { Ends::Normal } else { result };
    let result = result.then(|| if expr::ty(tree, x) == ty::NEVER { Ends::Leaves } else { Ends::Normal });
    if result == Ends::Leaves && from_todo(cx, tree, x) { Ends::Continues } else { result }
}

fn never_loop(cx: &mut Cx, tree: &Tree) {
    for k in expr::walk(cx, tree).order {
        match tree.exprs[k as usize].e {
            E::Loop(label, body) | E::For(label, _, _, _, body) => once(cx, tree, k, label, None, body),
            E::While(label, condition, body) => once(cx, tree, k, label, Some(condition), body),
            E::Call(f, ref args) => reduction(cx, tree, k, f, args),
            _ => {}
        }
    }
}

fn once(cx: &mut Cx, tree: &Tree, k: Id, label: u32, condition: Option<Id>, body: Id) {
    let node = expr::node(cx, tree, k);
    if !written(cx, tree, k) || !matches!(node, K::Loop | K::For | K::While) || !written(cx, tree, body) {
        return;
    }
    let mut f = Flow { tree, main: label, blocks: vec![] };
    let condition = condition.map_or(Ends::Normal, |c| ends(cx, &mut f, c));
    if condition.then(|| ends(cx, &mut f, body)) == Ends::Leaves {
        cx.emit(&NEVER_LOOP, expr::at(tree, k), "this loop never actually loops", vec![]);
    }
}

/// `iter.for_each(|x| panic!())`
fn reduction(cx: &mut Cx, tree: &Tree, k: Id, f: Id, args: &[Id]) {
    if expr::node(cx, tree, k) != K::Method || !written(cx, tree, k) {
        return;
    }
    let Some(d) = cx.called(tree, f) else { return };
    if !matches!(cx.method_of(d), Some(MethodOf::Trait("Iterator", "core"))) {
        return;
    }
    let closure = match (cx.name(d), args.len()) {
        ("for_each" | "all" | "any" | "try_for_each" | "reduce", 2) => args[1],
        ("fold" | "try_fold", 3) => args[2],
        _ => return,
    };
    let E::Closure(n) = tree.exprs[closure as usize].e else { return };
    let body = cx.low.c.closures[n as usize].body;
    let returns = expr::subtree(cx, tree, body).into_iter().any(|y| matches!(tree.exprs[y as usize].e, E::Return(_)));
    if expr::ty(tree, body) == ty::NEVER && !returns {
        cx.emit(&NEVER_LOOP, expr::at(tree, k), "this iterator reduction never loops (closure always diverges)", vec![]);
    }
}
