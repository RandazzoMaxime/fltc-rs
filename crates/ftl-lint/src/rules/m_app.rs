//! Longer ways to what a method of the library does.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, P, Pid, Tree};
use ftl_types::ty::Kind;

use crate::rules::mutil::*;
use crate::{Cx, Group, Lint, Pass, Rule, lint, parents};
use crate::rules::m_app_b::*;
use crate::rules::m_app_c::*;

pub(super) static CLONE_COPY: Lint = lint("clippy::clone_on_copy", Group::Complexity);

pub(super) static EXPECT_FUN: Lint = lint("clippy::expect_fun_call", Group::Perf);

pub(super) static SORT_BY: Lint = lint("clippy::unnecessary_sort_by", Group::Complexity);

pub(super) static FOLD: Lint = lint("clippy::unnecessary_fold", Group::Style);

pub(super) static CONTAINS: Lint = lint("clippy::manual_contains", Group::Perf);

pub(super) static SATURATING: Lint = lint("clippy::manual_saturating_arithmetic", Group::Style);

pub(super) static REPEAT_N: Lint = lint("clippy::manual_repeat_n", Group::Style);

pub(super) static IO_OTHER: Lint = lint("clippy::io_other_error", Group::Style);

pub(super) static MAP_OR_IDENTITY: Lint = lint("clippy::map_or_identity", Group::Complexity);

pub static RULES: &[Rule] = &[Rule {
    lints: &[&CLONE_COPY, &EXPECT_FUN, &SORT_BY, &FOLD, &CONTAINS, &SATURATING, &REPEAT_N, &IO_OTHER, &MAP_OR_IDENTITY],
    pass: Pass::Body(app),
}];

pub(super) fn app(cx: &mut Cx, tree: &Tree) {
    let mut up = None;
    for k in 0..tree.exprs.len() as Id {
        function(cx, tree, k, &mut up);
        let Some(m) = mcall_any(cx, tree, k) else { continue };
        if !m.std {
            continue;
        }
        if m.of == "Clone" && m.name == "clone" && m.args.is_empty() {
            clone_on_copy(cx, tree, k, m.recv, Some(m.recv_raw), &mut up);
        }
        if m.name == "expect" && m.args.len() == 1 && matches!(m.of, "Option" | "Result") {
            // Not in what runs when the program is built.
            let up = up.get_or_insert_with(|| parents(tree));
            let mut x = k;
            while x != Id::MAX && !matches!(tree.exprs[x as usize].e, E::Ahead(_)) {
                x = up[x as usize];
            }
            if x == Id::MAX {
                expect_fun_call(cx, tree, &m);
            }
        }
        if m.name == "map_or" && m.args.len() == 2 && matches!(m.of, "Option" | "Result") && is_identity(cx, tree, m.args[1]) {
            let msg = format!("expression can be simplified using `{}::unwrap_or()`", m.of);
            cx.emit(&MAP_OR_IDENTITY, m.at, msg, vec![(crate::NOWHERE, "help: consider using `unwrap_or`".into())]);
        }
        let Some(m) = mcall(cx, tree, k) else { continue };
        match (m.of, m.name, m.args.len()) {
            ("slice", "sort_by" | "sort_unstable_by", 1) => sort_by(cx, tree, &m),
            ("Iterator", "fold", 2) => fold(cx, tree, &m),
            ("Iterator", "any", 1) => contains(cx, tree, &m),
            ("Option", "unwrap_or", 1) => saturating(cx, tree, &m, Some(m.args[0])),
            ("Option", "unwrap_or_default", 0) => saturating(cx, tree, &m, None),
            ("Iterator", "take", 1) => repeat_n(cx, tree, &m),
            _ => {}
        }
    }
}

/// `Clone::clone(&x)`, `io::Error::new(ErrorKind::Other, e)`.
pub(super) fn function(cx: &mut Cx, tree: &Tree, k: Id, up: &mut Option<Vec<Id>>) {
    let Some((d, args)) = path_call(cx, tree, k) else { return };
    let at = tree.spans[k as usize];
    if macro_written(cx, at) || node_kind(cx, at) != K::Call {
        return;
    }
    let name = std_name(cx, d);
    if name == "clone" && args.len() == 1 && cx.name(cx.parent(d)) == "Clone" {
        let arg = args[0];
        clone_on_copy(cx, tree, k, arg, None, up);
    }
    if name == "new" && args.len() == 2 && peeled(cx, ty(tree, k)) == "Error" && msrv(cx, 1, 74) {
        let kind = or_init(cx, tree, args[0]);
        let is_other = matches!(ctor(cx, tree, kind), Some(("Other", _)))
            || matches!(tree.exprs[kind as usize].e, E::Adt(v, ..) if std_name(cx, v) == "Other");
        let kind_type = adt_path(cx, ty(tree, kind));
        if is_other && kind_type == "ErrorKind" && adt_path(cx, ty(tree, k)) == "Error" && !in_macro(cx, tree, args[0]) {
            let help = (crate::NOWHERE, "help: use `std::io::Error::other`".into());
            cx.emit(&IO_OTHER, at, "this can be `std::io::Error::other(_)`", vec![help]);
        }
    }
}

pub(super) fn adt_path<'a>(cx: &Cx<'_, 'a>, t: ftl_types::ty::Ty) -> &'a str {
    std_adt(cx, t)
}

pub(super) fn clone_on_copy(cx: &mut Cx, tree: &Tree, k: Id, recv: Id, passed: Option<Id>, up: &mut Option<Vec<Id>>) {
    let t = ty(tree, k);
    // What is cloned through two references is left.
    if let Some(raw) = passed
        && let Kind::Ref(_, inner) = cx.kind(ty(tree, raw))
        && matches!(cx.kind(inner), Kind::Ref(..))
    {
        return;
    }
    if !is_copy(cx, t) {
        return;
    }
    // `let ref y = x.clone()` borrows the copy.
    use ftl_types::tree::Stmt;
    let by_ref = tree.exprs.iter().any(|x| {
        let E::Block(ref stmts, _) = x.e else { return false };
        stmts.iter().any(|s| {
            let Stmt::Let(p, Some(v), _) = *s else { return false };
            v == k && matches!(tree.pats[p as usize].p, P::Bind(_, ftl_types::tree::By::Ref | ftl_types::tree::By::RefMut, _))
        })
    });
    if by_ref {
        return;
    }
    let up = up.get_or_insert_with(|| parents(tree));
    let mut p = up[k as usize];
    while p != Id::MAX && tree.spans[p as usize] == tree.spans[k as usize] {
        p = up[p as usize];
    }
    if p != Id::MAX {
        // `&x.clone()` is not `&x`.
        match tree.exprs[p as usize].e {
            E::Ref(..) if node_kind(cx, tree.spans[p as usize]) == K::Ref || node_kind(cx, tree.spans[p as usize]) == K::RefMut => return,
            E::Call(_, ref args) if node_kind(cx, tree.spans[p as usize]) == K::Method => {
                // A method that borrows its receiver changes the copy only.
                let first = args.first().copied();
                if first.is_some_and(|a| strip(tree, a) == k && a != k) {
                    return;
                }
            }
            _ => {}
        }
    }
    let at = tree.spans[k as usize];
    let msg = format!("using `clone` on type `{}` which implements the `Copy` trait", cx.low.c.show(t));
    let help = if matches!(cx.kind(ty(tree, recv)), Kind::Ref(..)) { "help: try dereferencing it" } else { "help: try removing the `clone` call" };
    cx.emit(&CLONE_COPY, at, msg, vec![(crate::NOWHERE, help.into())]);
}

pub(super) fn expect_fun_call<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    if in_macro(cx, tree, m.recv) {
        return;
    }
    // What gives the text: without `&`, `as_str` and the like.
    let mut x = peel_block(tree, m.args[0]);
    loop {
        match tree.exprs[x as usize].e {
            E::Ref(false, y) if peeled(cx, ty(tree, y)) != "str" => x = y,
            E::OverDeref(y) | E::Coerce(y) | E::Deref(y) => x = y,
            _ => match mcall_any(cx, tree, x) {
                Some(c) if matches!(c.name, "as_str" | "as_ref") && c.args.is_empty() && matches!(peeled(cx, ty(tree, c.recv)), "str" | "String") => x = c.recv,
                _ => break,
            },
        }
    }
    let mut calls = false;
    let mut returns = false;
    let macro_call = node_kind(cx, tree.spans[x as usize]) == K::MacroCall || cx.from_macro(tree.spans[x as usize].0);
    let mut ahead = std::collections::HashSet::new();
    each(cx, tree, x, &mut |y| {
        if let E::Ahead(z) = tree.exprs[y as usize].e {
            each(cx, tree, z, &mut |w| _ = ahead.insert(w));
        }
    });
    each(cx, tree, x, &mut |y| {
        if ahead.contains(&y) {
            return;
        }
        calls |= matches!(tree.exprs[y as usize].e, E::Call(..) | E::CallTrait(..) | E::Format(_));
        returns |= matches!(tree.exprs[y as usize].e, E::Return(_));
    });
    if (calls || macro_call && !matches!(tree.exprs[x as usize].e, E::Str(_))) && !returns {
        cx.emit(&EXPECT_FUN, m.name_at, "function call inside of `expect`", vec![]);
    }
}

/// The names that the parameters of a closure bind, in order.
pub(super) fn names(cx: &Cx, tree: &Tree, p: Pid, out: &mut Vec<(String, Pid)>) -> bool {
    match &tree.pats[p as usize].p {
        P::Wild => true,
        P::Bind(_, _, None) => {
            let (a, node) = tree.pat_spans[p as usize];
            let text = crate::syntax::snippet(cx.low.c.r.s, a, node);
            out.push((text.rsplit([' ', '&']).next().unwrap_or("").to_string(), p));
            true
        }
        P::Tuple(l) => l.iter().all(|q| names(cx, tree, q.1, out)),
        P::Adt(_, l) => l.iter().all(|q| names(cx, tree, q.1, out)),
        P::Deref(q) => names(cx, tree, *q, out),
        P::Slice(a, rest, b) => a.iter().chain(rest.iter()).chain(b.iter()).all(|&q| names(cx, tree, q, out)),
        _ => false,
    }
}

/// A text with the words that are in `names` replaced by their places.
pub(super) fn numbered(text: &str, names: &[(String, Pid)], mark: char) -> String {
    let mut out = String::new();
    let mut word = String::new();
    for c in text.chars().chain(std::iter::once('\0')) {
        if c == '_' || c.is_alphanumeric() {
            word.push(c);
            continue;
        }
        match names.iter().position(|n| n.0 == word) {
            // Not a field or method of this name.
            Some(k) if !out.ends_with('.') => {
                out.push(mark);
                out.push_str(&k.to_string());
            }
            _ => out.push_str(&word),
        }
        word.clear();
        if c != '\0' {
            out.push(c);
        }
    }
    out
}
