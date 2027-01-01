//! `let_underscore_lock`, `let_underscore_future` and `ineffective_open_options`.

use ftl_types::tree::{E, Id, P, Stmt, Tree};

use super::mutil::{Mcall, implements, lit_bool, mcall, std_adt};
use crate::expr::at;
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static LOCK: Lint = lint("clippy::let_underscore_lock", Group::Correctness);
static FUTURE: Lint = lint("clippy::let_underscore_future", Group::Suspicious);
static OPEN: Lint = lint("clippy::ineffective_open_options", Group::Suspicious);

pub static RULES: &[Rule] = &[
    Rule { lints: &[&LOCK, &FUTURE], pass: Pass::Body(underscore) },
    Rule { lints: &[&OPEN], pass: Pass::Body(options) },
];

fn underscore(cx: &mut Cx, tree: &Tree) {
    for e in &tree.exprs {
        let E::Block(ref stmts, _) = e.e else { continue };
        for s in stmts {
            let Stmt::Let(p, Some(v), _) = *s else { continue };
            if !matches!(tree.pats[p as usize].p, P::Wild) || cx.macro_written(tree.spans[v as usize]) {
                continue;
            }
            let t = tree.exprs[v as usize].ty;
            if matches!(std_adt(cx, t), "MutexGuard" | "RwLockReadGuard" | "RwLockWriteGuard") {
                let help = "help: consider using an underscore-prefixed named binding or dropping explicitly with `std::mem::drop`";
                cx.emit(&LOCK, at(tree, v), "non-binding `let` on a synchronization lock", vec![(NOWHERE, help.into())]);
            } else if !typed(cx, tree, v) && implements(cx, t, &["core", "future", "Future"]) {
                let help = "help: consider awaiting the future or dropping explicitly with `std::mem::drop`";
                cx.emit(&FUTURE, at(tree, v), "non-binding `let` on a future", vec![(NOWHERE, help.into())]);
            }
        }
    }
}

/// Whether the `let` of `value` writes a type: `let _: T = value` is meant to discard.
fn typed(cx: &Cx, tree: &Tree, value: Id) -> bool {
    let (a, x) = at(tree, value);
    let ast = cx.ast(a);
    let first = crate::syntax::first_token(ast, x) as usize;
    let start = |k: usize| ast.tokens.start[k] as usize;
    first >= 2 && !cx.low.c.r.s.text[start(first - 2)..start(first - 1)].starts_with('_')
}

/// `.name(true)` on `OpenOptions`.
fn sets(tree: &Tree, m: &Mcall, name: &str) -> bool {
    m.std && m.of == "OpenOptions" && m.name == name && m.args.len() == 1 && lit_bool(tree, m.args[0]) == Some(true)
}

fn options(cx: &mut Cx, tree: &Tree) {
    for k in 0..tree.exprs.len() as Id {
        let Some(m) = mcall(cx, tree, k) else { continue };
        let (first, second) = if sets(tree, &m, "write") {
            (true, "append")
        } else if sets(tree, &m, "append") {
            (false, "write")
        } else {
            continue;
        };
        let mut inner = mcall(cx, tree, m.recv);
        while let Some(i) = inner {
            if sets(tree, &i, second) {
                let write = if first { &m } else { &i };
                let help = "help: remove it";
                cx.emit(&OPEN, write.name_at, "unnecessary use of `.write(true)` because there is `.append(true)`", vec![(NOWHERE, help.into())]);
                break;
            }
            inner = mcall(cx, tree, i.recv);
        }
    }
}
