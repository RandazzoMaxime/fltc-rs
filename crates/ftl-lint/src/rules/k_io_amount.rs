//! `unused_io_amount`: how many bytes a `read` or a `write` handled is thrown away.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, P, Pid, Stmt, Tree};

use crate::{Cx, Group, Lint, MethodOf, NOWHERE, Pass, Rule, expr, lint};

static UNUSED_IO_AMOUNT: Lint = lint("clippy::unused_io_amount", Group::Correctness);

pub static RULES: &[Rule] = &[Rule { lints: &[&UNUSED_IO_AMOUNT], pass: Pass::Body(unused_amount) }];

fn unused_amount(cx: &mut Cx, tree: &Tree) {
    // An implementation of these traits knows more about its amounts.
    if ["std", "alloc", "core"].iter().any(|c| cx.in_impl_of("Read", c) || cx.in_impl_of("Write", c)) {
        return;
    }
    let walk = expr::walk(cx, tree);
    for &b in &walk.order {
        let E::Block(ref stmts, end) = tree.exprs[b as usize].e else { continue };
        for s in stmts {
            let Stmt::Expr(y) = *s else { continue };
            // Without a `;`, an `if` or a `match` has the type of its arms.
            if matches!(expr::node(cx, tree, y), K::If | K::Match) && !semicolon(cx, tree, y) {
                continue;
            }
            check(cx, tree, y);
        }
        if let Some(y) = end
            && matches!(expr::node(cx, tree, y), K::If | K::Match)
        {
            check(cx, tree, y);
        }
    }
}

fn semicolon(cx: &Cx, tree: &Tree, x: Id) -> bool {
    let text = expr::snippet(cx, tree, x);
    let all = &cx.low.c.r.s.text;
    let end = text.as_ptr() as usize - all.as_ptr() as usize + text.len();
    all.get(end..).is_some_and(|rest| rest.trim_start().starts_with(';'))
}

fn check(cx: &mut Cx, tree: &Tree, x: Id) {
    if !expr::written(cx, tree, x) {
        return;
    }
    match tree.exprs[x as usize].e {
        E::If(cond, ..) if expr::node(cx, tree, x) == K::If => {
            if let E::Let(p, value) = tree.exprs[cond as usize].e
                && ignored(cx, tree, p, "Ok")
            {
                say(cx, tree, cond, value);
            }
        }
        E::Match(value, ref arms) if expr::node(cx, tree, x) == K::Match => {
            if let [a, b] = &arms[..] {
                let takes = |cx: &mut Cx, arm: &(Pid, Option<Id>, Id), variant: &str| {
                    arm.1.is_none() && !panics(cx, tree, arm.0) && ignored(cx, tree, arm.0, variant)
                };
                if takes(cx, a, "Ok") && takes(cx, b, "Err") || takes(cx, b, "Ok") && takes(cx, a, "Err") {
                    say(cx, tree, value, value);
                }
            }
        }
        _ => say(cx, tree, x, x),
    }
}

/// `Ok(_)`, `Ok(..)` or any `Err(..)`.
fn ignored(cx: &mut Cx, tree: &Tree, p: Pid, variant: &str) -> bool {
    let p = expr::without_deref(tree, p);
    let P::Adt(d, ref fields) = tree.pats[p as usize].p else { return false };
    cx.name(d) == variant
        && cx.crate_of(d) == "core"
        && (variant == "Err" || fields.is_empty() || fields.len() == 1 && matches!(tree.pats[fields[0].1 as usize].p, P::Wild))
}

/// Whether the arm of this pattern is written as `panic!` or `unreachable!`, which may leave no trace in the tree.
fn panics(cx: &Cx, tree: &Tree, p: Pid) -> bool {
    let (a, n) = tree.pat_spans[p as usize];
    let pattern = crate::syntax::snippet(cx.low.c.r.s, a, n);
    let all = &cx.low.c.r.s.text;
    let end = pattern.as_ptr() as usize - all.as_ptr() as usize + pattern.len();
    let Some(body) = all.get(end..).and_then(|rest| rest.split_once("=>")) else { return false };
    let body = body.1.trim_start_matches(|c: char| c == '{' || c.is_whitespace());
    let body = ["std::", "core::"].iter().find_map(|p| body.strip_prefix(p)).unwrap_or(body);
    body.starts_with("panic!") || body.starts_with("unreachable!")
}

/// The method that is called, with its receiver.
fn method<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, x: Id) -> Option<(&'a str, u32, Id)> {
    let (f, args) = match tree.exprs[x as usize].e {
        E::Call(f, ref args) | E::CallTrait(_, f, ref args) => (f, args),
        _ => return None,
    };
    if expr::node(cx, tree, x) != K::Method {
        return None;
    }
    let d = cx.called(tree, f)?;
    Some((cx.name(d), d, *args.first()?))
}

fn say(cx: &mut Cx, tree: &Tree, shown: Id, mut x: Id) {
    loop {
        x = expr::unadjusted(tree, x);
        match tree.exprs[x as usize].e {
            E::Try(y, ..) => x = y,
            _ => {
                let Some((name, d, receiver)) = method(cx, tree, x) else { return };
                if matches!(name, "unwrap" | "expect" | "unwrap_or" | "unwrap_or_else" | "ok" | "is_ok" | "is_err" | "or_else" | "or") {
                    x = receiver;
                    continue;
                }
                if !matches!(name, "read" | "write" | "read_vectored" | "write_vectored") || !matches!(cx.crate_of(d), "std" | "alloc" | "core") {
                    return;
                }
                let Some(MethodOf::Trait(of @ ("Read" | "Write"), _)) = cx.method_of(d) else { return };
                let (text, fix) = if of == "Read" {
                    ("read amount is not handled", "help: use `Read::read_exact` instead, or handle partial reads")
                } else {
                    ("written amount is not handled", "help: use `Write::write_all` instead, or handle partial writes")
                };
                let notes = if name.ends_with("vectored") { vec![] } else { vec![(NOWHERE, fix.into())] };
                cx.emit(&UNUSED_IO_AMOUNT, tree.spans[shown as usize], text, notes);
                return;
            }
        }
    }
}
