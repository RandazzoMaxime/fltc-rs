//! More of `m_str`.


use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::CHAR;

use crate::rules::mutil::*;
use crate::{Cx, parents};
use crate::rules::m_str::*;

pub(super) fn splitn<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>, up: &mut Option<Vec<Id>>) {
    let Some(count) = lit_int(tree, m.args[0]) else { return };
    if count <= 1 {
        let empty = lit_str(tree, m.recv).is_some_and(|s| s.is_empty()) || matches!(tree.exprs[m.recv as usize].e, E::Array(ref l) if l.is_empty());
        if empty {
            return;
        }
        let (msg, note) = if count == 0 {
            (format!("`{}` called with `0` splits", m.name), "the resulting iterator will always return `None`".to_string())
        } else {
            let what = if m.of == "slice" { "slice" } else { "string" };
            (format!("`{}` called with `1` split", m.name), format!("the resulting iterator will always return the entire {what} followed by `None`"))
        };
        cx.emit(&SUSPICIOUS_SPLITN, m.at, msg, vec![(crate::NOWHERE, format!("note: {note}"))]);
        return;
    }
    if m.of != "str" || m.name.ends_with("_mut") {
        return;
    }
    // What is taken of the result: `next`, `nth(n)` or `skip(n).next()`.
    let up = up.get_or_insert_with(|| parents(tree));
    let call = |cx: &mut Cx<'_, 'a>, of: Id| {
        let p = up[of as usize];
        (p != Id::MAX).then(|| mcall(cx, tree, p)).flatten().filter(|p| p.recv == of && p.is("Iterator", p.name))
    };
    let used = call(cx, m.k);
    let used = used.and_then(|u| match (u.name, u.args.len()) {
        ("next", 0) => Some((0, u.k)),
        ("nth", 1) => Some((lit_int(tree, u.args[0])?, u.k)),
        ("skip", 1) => {
            let next = call(cx, u.k).filter(|n| n.name == "next")?;
            Some((lit_int(tree, u.args[0])?, next.k))
        }
        _ => None,
    });
    let manual = count == 2 && msrv(cx, 1, 52);
    let r = if m.name == "splitn" { "" } else { "r" };
    match used {
        Some((n, _)) if count > n + 1 => cx.emit(&NEEDLESS_SPLITN, m.at, format!("unnecessary use of `{r}splitn`"), vec![]),
        Some((_, last)) if manual => {
            // Up to the `unwrap` or `?` that follows.
            let after = up[last as usize];
            let whole = (after != Id::MAX)
                && (matches!(tree.exprs[after as usize].e, E::Try(..)) || mcall(cx, tree, after).is_some_and(|u| u.name == "unwrap"));
            let at = tree.spans[if whole { after } else { last } as usize];
            cx.emit(&SPLIT_ONCE, at, format!("manual implementation of `{r}split_once`"), vec![]);
        }
        _ => {}
    }
}

pub(super) fn sliced_bytes<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let (E::Index(of, i) | E::OverIndex(of, i)) = tree.exprs[m.recv as usize].e else { return };
    let E::Adt(d, ref fields, None) = tree.exprs[i as usize].e else { return };
    if std_name(cx, d).starts_with("Range") && !fields.is_empty() && matches!(peeled(cx, ty(tree, of)), "str" | "String") {
        cx.emit(&SLICED_BYTES, m.at, "calling `as_bytes` after slicing a string", vec![]);
    }
}

pub(super) fn redundant_as_str<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    if !m.args.is_empty() || !matches!(m.name, "as_bytes" | "is_empty") {
        return;
    }
    let Some(f) = inner(cx, tree, m) else { return };
    if f.is("String", "as_str") && f.args.is_empty() && std_adt(cx, ty(tree, f.recv)) == "String" {
        let msg = "this `as_str` is redundant and can be removed as the method immediately following exists on `String` too";
        cx.emit(&REDUNDANT_AS_STR, f.name_at, msg, vec![]);
    }
}

pub(super) fn join<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    if !lit_str(tree, m.args[0]).is_some_and(|s| s.is_empty()) {
        return;
    }
    let Some(c) = inner(cx, tree, m) else { return };
    if !c.is("Iterator", "collect") || std_adt(cx, ty(tree, c.k)) != "Vec" {
        return;
    }
    if adt_args(cx, ty(tree, c.k)).first().is_some_and(|&t| std_adt(cx, t) == "String") {
        let msg = "called `.collect::<Vec<String>>().join(\"\")` on an iterator";
        cx.emit(&UNNECESSARY_JOIN, c.name_at, msg, vec![(crate::NOWHERE, "help: consider using `collect::<String>()`".into())]);
    }
}

pub(super) fn absolute_join<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    if !matches!(peeled(cx, ty(tree, m.recv)), "Path" | "PathBuf") {
        return;
    }
    let arg = m.args[0];
    if lit_str(tree, arg).is_some_and(|s| matches!(s.first(), Some(b'/' | b'\\'))) {
        cx.emit(&ABSOLUTE_JOIN, tree.spans[arg as usize], "argument to `Path::join` starts with a path separator", vec![]);
    }
}

/// `s.chars().next() == Some('a')`, which `starts_with` says.
pub(super) fn comparison<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, k: Id) {
    let at = tree.spans[k as usize];
    if macro_written(cx, at) || !matches!(node_kind(cx, at), K::Eq | K::Ne) {
        return;
    }
    let (a, b) = match tree.exprs[k as usize].e {
        E::Bin(_, a, b) => (a, b),
        E::Call(_, ref args) if args.len() == 2 => (unref(tree, args[0]), unref(tree, args[1])),
        _ => return,
    };
    if !compared(cx, tree, at, a, b) {
        compared(cx, tree, at, b, a);
    }
}

/// Without the reference that `==` takes.
pub(super) fn unref(tree: &Tree, x: Id) -> Id {
    match tree.exprs[x as usize].e {
        E::Ref(false, y) => y,
        _ => x,
    }
}

pub(super) fn compared<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, at: (u32, u32), chain: Id, other: Id) -> bool {
    let Some(mut m) = mcall(cx, tree, chain) else { return false };
    let mut unwrapped = false;
    if m.name == "unwrap" && m.args.is_empty() {
        let Some(f) = inner(cx, tree, &m) else { return false };
        (m, unwrapped) = (f, true);
    }
    let last = m.name == "last" || m.name == "next_back";
    if !(last || m.name == "next") || !m.args.is_empty() || !m.std {
        return false;
    }
    let Some(chars) = inner(cx, tree, &m) else { return false };
    if !chars.is("str", "chars") {
        return false;
    }
    let fits = if unwrapped {
        matches!(tree.exprs[other as usize].e, E::Int(_)) && ty(tree, other) == CHAR
    } else {
        matches!(ctor(cx, tree, other), Some(("Some", _)))
    };
    if fits {
        let (lint, suggest) = if last { (&LAST_CMP, "ends_with") } else { (&NEXT_CMP, "starts_with") };
        cx.emit(lint, at, format!("you should use the `{suggest}` method"), vec![]);
    }
    fits
}

pub static RULES: &[crate::Rule] = &[];
