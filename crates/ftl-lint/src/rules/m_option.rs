//! Calls on `Option` and `Result` that there is a shorter one for.

use ftl_types::tree::{E, Id, Tree};

use crate::rules::mutil::*;
use crate::{Cx, Group, Lint, Pass, Rule, lint, parents};
use crate::rules::m_option_b::*;

pub(super) static OK_EXPECT: Lint = lint("clippy::ok_expect", Group::Style);

pub(super) static ERR_EXPECT: Lint = lint("clippy::err_expect", Group::Style);

pub(super) static SEARCH: Lint = lint("clippy::search_is_some", Group::Complexity);

pub(super) static GET_CHECK: Lint = lint("clippy::unnecessary_get_then_check", Group::Suspicious);

pub(super) static FIRST_CHECK: Lint = lint("clippy::unnecessary_first_then_check", Group::Complexity);

pub(super) static AS_DEREF: Lint = lint("clippy::needless_option_as_deref", Group::Complexity);

pub(super) static TAKE: Lint = lint("clippy::needless_option_take", Group::Complexity);

pub(super) static ASREF: Lint = lint("clippy::useless_asref", Group::Complexity);

pub(super) static INTO_ITER_REF: Lint = lint("clippy::into_iter_on_ref", Group::Style);

pub(super) static ZIP_NONE: Lint = lint("clippy::option_zip_none", Group::Suspicious);

pub(super) static OR_THEN: Lint = lint("clippy::or_then_unwrap", Group::Complexity);

pub(super) static LITERAL: Lint = lint("clippy::unnecessary_literal_unwrap", Group::Complexity);

pub(super) static OBFUSCATED: Lint = lint("clippy::obfuscated_if_else", Group::Style);

pub static RULES: &[Rule] = &[Rule {
    lints: &[&OK_EXPECT, &ERR_EXPECT, &SEARCH, &GET_CHECK, &FIRST_CHECK, &AS_DEREF, &TAKE, &ASREF, &INTO_ITER_REF, &ZIP_NONE, &OR_THEN, &LITERAL, &OBFUSCATED],
    pass: Pass::Body(options),
}];

pub(super) const DEBUG: &[&str] = &["core", "fmt", "Debug"];

pub(super) fn options(cx: &mut Cx, tree: &Tree) {
    let mut up = None;
    for k in 0..tree.exprs.len() as Id {
        zip_call(cx, tree, k);
        let Some(m) = mcall(cx, tree, k) else { continue };
        if !m.std {
            continue;
        }
        match (m.of, m.name, m.args.len()) {
            ("Result" | "Option", "expect", 1) => {
                expect_after(cx, tree, &m);
                literal(cx, tree, &m);
            }
            ("Option" | "Result", "unwrap" | "expect_err" | "unwrap_err" | "unwrap_unchecked" | "unwrap_err_unchecked", _) => {
                literal(cx, tree, &m);
                if m.name == "unwrap" {
                    or_then(cx, tree, &m);
                }
            }
            ("Option" | "Result", "unwrap_or" | "unwrap_or_default" | "unwrap_or_else", _) => {
                literal(cx, tree, &m);
                obfuscated(cx, tree, &m, &mut up);
            }
            ("Option", "is_some" | "is_none", 0) => is_some(cx, tree, &m, &mut up),
            ("Option", "as_deref" | "as_deref_mut", 0) => as_deref(cx, tree, &m, &mut up),
            ("Option", "take", 0) => take(cx, tree, &m),
            ("AsRef", "as_ref", 0) | ("AsMut", "as_mut", 0) => as_ref(cx, tree, &m, &mut up),
            ("Option", "as_ref" | "as_mut", 0) => as_ref_clone(cx, tree, &m, &mut up),
            ("IntoIterator", "into_iter", 0) => into_iter_ref(cx, tree, &m),
            ("Iterator", "zip", 1) | ("Option", "zip", 1)
                if m.of == "Option" && (matches!(ctor(cx, tree, m.args[0]), Some(("None", _))) || matches!(ctor(cx, tree, m.recv), Some(("None", _)))) => {
                    cx.emit(&ZIP_NONE, m.at, "calling `zip` with `Option::None` always yields `None`", vec![]);
                }
            _ => {}
        }
    }
}

/// `Option::zip(a, None)`.
pub(super) fn zip_call(cx: &mut Cx, tree: &Tree, k: Id) {
    let Some((d, args)) = path_call(cx, tree, k) else { return };
    if args.len() != 2 || std_name(cx, d) != "zip" || macro_written(cx, tree.spans[k as usize]) {
        return;
    }
    if node_kind(cx, tree.spans[k as usize]) == ftl_syntax::Kind::Method || std_adt(cx, ty(tree, k)) != "Option" {
        return;
    }
    if args.iter().any(|&a| matches!(ctor(cx, tree, strip(tree, a)), Some(("None", _)))) {
        cx.emit(&ZIP_NONE, tree.spans[k as usize], "calling `zip` with `Option::None` always yields `None`", vec![]);
    }
}

/// `ok().expect()` and `err().expect()`.
pub(super) fn expect_after<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let Some(f) = inner(cx, tree, m) else { return };
    if !f.std || f.of != "Result" || !f.args.is_empty() {
        return;
    }
    let args = adt_args(cx, ty(tree, f.recv));
    if std_adt(cx, ty(tree, f.recv)) != "Result" || args.len() != 2 {
        return;
    }
    match f.name {
        "ok" if implements(cx, args[1], DEBUG) => {
            let help = "help: call `expect()` directly on the `Result`".into();
            cx.emit(&OK_EXPECT, m.at, "called `ok().expect()` on a `Result` value", vec![(crate::NOWHERE, help)]);
        }
        "err" if implements(cx, args[0], DEBUG) && msrv(cx, 1, 17) => {
            cx.emit(&ERR_EXPECT, f.name_at, "called `.err().expect()` on a `Result` value", vec![(crate::NOWHERE, "help: try `expect_err`".into())]);
        }
        _ => {}
    }
}

pub(super) fn or_then<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let Some(f) = inner(cx, tree, m) else { return };
    if !(f.name == "or" && f.std && f.args.len() == 1) {
        return;
    }
    let (title, variant) = match std_adt(cx, ty(tree, f.recv)) {
        "Option" => ("found `.or(Some(…)).unwrap()`", "Some"),
        "Result" => ("found `.or(Ok(…)).unwrap()`", "Ok"),
        _ => return,
    };
    if matches!(ctor(cx, tree, f.args[0]), Some((v, _)) if v == variant) {
        cx.emit(&OR_THEN, f.name_at, title, vec![(crate::NOWHERE, "help: try `unwrap_or(..)`".into())]);
    }
}

/// `unwrap` of what is written as `Some(..)`, `None`, `Ok(..)` or `Err(..)`.
pub(super) fn literal<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let init = or_init(cx, tree, m.recv);
    if in_macro(cx, tree, init) {
        return;
    }
    let init = strip(tree, init);
    let at = tree.spans[init as usize];
    let written = matches!(node_kind(cx, at), ftl_syntax::Kind::Call | ftl_syntax::Kind::Path);
    let Some((c, _)) = ctor(cx, tree, init) else { return };
    if !written || !matches!(c, "Some" | "None" | "Ok" | "Err") {
        return;
    }
    let msg = format!("used `{}()` on `{c}` value", m.name);
    cx.emit(&LITERAL, m.at, msg, vec![(crate::NOWHERE, format!("help: remove the `{c}` and `{}()`", m.name))]);
}

/// `find(..).is_some()`, `get(..).is_none()`, `first().is_some()`.
pub(super) fn is_some<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>, up: &mut Option<Vec<Id>>) {
    let some = m.name == "is_some";
    let Some(f) = inner(cx, tree, m) else { return };
    if !f.std {
        return;
    }
    match (f.name, f.args.len()) {
        ("find" | "position" | "rposition", 1) if f.of == "Iterator" => {
            let msg = format!("called `{}()` after searching an `Iterator` with `{}`", m.name, f.name);
            let at = if some { f.name_at } else { m.at };
            let help = if some { "help: consider using `any(..)`" } else { "help: consider using `!_.any(..)`" };
            cx.emit(&SEARCH, at, msg, vec![(crate::NOWHERE, help.into())]);
        }
        ("find", 1) if f.of == "str" => {
            let string = |cx: &Cx, x: Id| matches!(peeled(cx, ty(tree, x)), "str" | "String");
            if string(cx, f.recv) && string(cx, f.args[0]) {
                let msg = format!("called `{}()` after calling `find()` on a string", m.name);
                let at = if some { f.name_at } else { m.at };
                let help = if some { "help: consider using `contains(..)`" } else { "help: consider using `!_.contains(..)`" };
                cx.emit(&SEARCH, at, msg, vec![(crate::NOWHERE, help.into())]);
            }
        }
        ("get", 1) => {
            let what = match std_adt(cx, ty(tree, f.recv)) {
                "HashSet" | "BTreeSet" => "contains",
                "HashMap" | "BTreeMap" => "contains_key",
                _ => return,
            };
            let name = text(cx, tree, f.args[0]);
            let msg = format!("unnecessary use of `get({name}).{}()`", m.name);
            cx.emit(&GET_CHECK, f.name_at, msg, vec![(crate::NOWHERE, format!("help: replace it with `{what}({name})`"))]);
        }
        ("first", 0) if f.of == "slice" => {
            let msg = format!("unnecessary use of `first().{}()` to check if slice {}", m.name, if some { "is not empty" } else { "is empty" });
            // `!a.is_empty()` takes the whole expression.
            let at = if some { m.at } else { f.name_at };
            cx.emit(&FIRST_CHECK, at, msg, vec![(crate::NOWHERE, "help: replace this with `is_empty()`".into())]);
        }
        _ => {}
    }
    _ = up;
}

pub(super) fn as_deref<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>, up: &mut Option<Vec<Id>>) {
    let t = ty(tree, m.k);
    if std_adt(cx, t) != "Option" || t != ty(tree, m.recv) {
        return;
    }
    let place = matches!(tree.exprs[m.recv as usize].e, E::Local(_) | E::Field(..) | E::Deref(_) | E::OverDeref(_) | E::Index(..) | E::OverIndex(..));
    // `as_deref_mut` of a variable reborrows it, so that it can be used again.
    if m.name == "as_deref_mut" && place {
        let Some(l) = local(tree, m.recv) else { return };
        if tree.exprs.iter().filter(|x| matches!(x.e, E::Local(n) if n == l)).count() > 1 {
            return;
        }
        let up = up.get_or_insert_with(|| parents(tree));
        let mut x = m.k;
        while x != Id::MAX {
            if matches!(tree.exprs[x as usize].e, E::For(..) | E::Loop(..) | E::While(..)) {
                return;
            }
            x = up[x as usize];
        }
        let mut captured = false;
        for x in &tree.exprs {
            if let E::Closure(n) = x.e {
                each(cx, tree, cx.low.c.closures[n as usize].body, &mut |y| captured |= y == m.k);
            }
        }
        if captured {
            return;
        }
    }
    cx.emit(&AS_DEREF, m.at, "derefed type is same as origin", vec![]);
}

pub(super) fn take<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    if std_adt(cx, ty(tree, m.recv)) != "Option" {
        return;
    }
    let mut x = m.recv;
    while let E::Ref(_, y) = tree.exprs[x as usize].e {
        x = y;
    }
    let E::Call(f, _) = tree.exprs[x as usize].e else { return };
    let Some(d) = cx.called(tree, f) else { return };
    // Not a place: what a function gives back.
    let name = cx.name(d);
    let help = format!("note: `{name}` creates a temporary value, so calling take() has no effect");
    cx.emit(&TAKE, m.at, "called `Option::take()` on a temporary value", vec![(crate::NOWHERE, help)]);
}
