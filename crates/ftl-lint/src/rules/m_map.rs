//! `map` and its kin, and what follows them.

use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::Kind;

use crate::rules::mutil::*;
use crate::{Cx, Group, Lint, Pass, Rule, lint};
use crate::rules::m_map_b::*;

pub(super) static FLATTEN: Lint = lint("clippy::map_flatten", Group::Complexity);

pub(super) static IDENTITY: Lint = lint("clippy::map_identity", Group::Complexity);

pub(super) static FLAT_IDENTITY: Lint = lint("clippy::flat_map_identity", Group::Complexity);

pub(super) static FILTER_IDENTITY: Lint = lint("clippy::filter_map_identity", Group::Complexity);

pub(super) static COLLECT_UNIT: Lint = lint("clippy::map_collect_result_unit", Group::Style);

pub(super) static AS_DEREF: Lint = lint("clippy::option_as_ref_deref", Group::Complexity);

pub(super) static OR_NONE: Lint = lint("clippy::option_map_or_none", Group::Style);

pub(super) static OR_INTO_OPTION: Lint = lint("clippy::result_map_or_into_option", Group::Style);

pub(super) static OK_OR: Lint = lint("clippy::manual_ok_or", Group::Style);

pub(super) static BIND: Lint = lint("clippy::bind_instead_of_map", Group::Complexity);

pub(super) static ALL_ANY: Lint = lint("clippy::map_all_any_identity", Group::Complexity);

pub(super) static INSPECT: Lint = lint("clippy::inspect_for_each", Group::Complexity);

pub(super) static NEXT_BACK: Lint = lint("clippy::manual_next_back", Group::Style);

pub(super) static SOME_FILTER: Lint = lint("clippy::some_filter", Group::Complexity);

pub static RULES: &[Rule] = &[Rule {
    lints: &[&FLATTEN, &IDENTITY, &FLAT_IDENTITY, &FILTER_IDENTITY, &COLLECT_UNIT, &AS_DEREF, &OR_NONE, &OR_INTO_OPTION, &OK_OR, &BIND, &ALL_ANY, &INSPECT, &NEXT_BACK, &SOME_FILTER],
    pass: Pass::Body(maps),
}];

pub(super) fn maps(cx: &mut Cx, tree: &Tree) {
    for k in 0..tree.exprs.len() as Id {
        let Some(m) = mcall(cx, tree, k) else { continue };
        if !m.std {
            continue;
        }
        match (m.of, m.name, m.args.len()) {
            ("Iterator", "flatten", 0) | ("Option", "flatten", 0) | ("Result", "flatten", 0) => flatten(cx, tree, &m),
            ("Iterator" | "Option" | "Result", "map", 1) | ("Result", "map_err", 1) => identity(cx, tree, &m),
            ("Iterator", "flat_map", 1) => {
                if identity_of(cx, tree, m.args[0]) {
                    cx.emit(&FLAT_IDENTITY, m.name_at, "use of `flat_map` with an identity function", vec![]);
                }
            }
            ("Iterator", "filter_map", 1) => {
                // Not on `[].iter()`, which has no type to go by.
                let empty = inner(cx, tree, &m).is_some_and(|f| matches!(tree.exprs[f.recv as usize].e, E::Array(ref l) if l.is_empty()));
                if is_identity(cx, tree, m.args[0]) && !empty {
                    cx.emit(&FILTER_IDENTITY, m.name_at, "use of `filter_map` with an identity function", vec![]);
                }
            }
            ("Iterator", "collect", 0) => collect(cx, tree, &m),
            ("Result", "map_or_else", 2) => {
                let none = closure(cx, tree, m.args[0]).is_some_and(|(_, b)| matches!(ctor(cx, tree, b), Some(("None", _))));
                if none && ctor_fn(cx, tree, m.args[1]) == "Some" {
                    cx.emit(&OR_INTO_OPTION, m.at, "called `map_or_else(|_| None, Some)` on a `Result` value", vec![(crate::NOWHERE, "help: consider using `ok`".into())]);
                }
            }
            ("Option" | "Result", "map_or", 2) => map_or(cx, tree, &m),
            ("Option" | "Result", "and_then" | "or_else", 1) => bind(cx, tree, &m),
            ("Iterator", "all" | "any", 1) => all_any(cx, tree, &m),
            ("Iterator", "for_each", 1) => {
                if let Some(f) = inner(cx, tree, &m)
                    && f.is("Iterator", "inspect")
                {
                    cx.emit(&INSPECT, f.name_at, "called `inspect(..).for_each(..)` on an `Iterator`", vec![]);
                }
            }
            ("Iterator", "next", 0) => {
                // `rev` asks for a `DoubleEndedIterator`.
                if let Some(f) = inner(cx, tree, &m)
                    && f.is("Iterator", "rev")
                    && f.args.is_empty()
                {
                    let at = after_receiver(cx, f.name_at);
                    cx.emit(&NEXT_BACK, at, "manual backwards iteration", vec![]);
                }
            }
            ("Option", "filter", 1) => some_filter(cx, tree, &m),
            _ => {}
        }
        if matches!(m.name, "map") {
            as_deref(cx, tree, &m);
        }
    }
}

pub(super) fn identity_of(cx: &Cx, tree: &Tree, x: Id) -> bool {
    is_identity(cx, tree, x) && untyped(cx, tree, x)
}

pub(super) fn flatten<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let E::Call(f, ref args) = tree.exprs[m.recv as usize].e else { return };
    let Some(d) = cx.called(tree, f) else { return };
    if args.len() != 2 || cx.name(d) != "map" || in_macro(cx, tree, m.recv) || node_kind(cx, tree.spans[m.recv as usize]) != ftl_syntax::Kind::Method {
        return;
    }
    let map = args[1];
    let (of, instead) = if m.of == "Iterator" {
        if returns_option(cx, tree, map) { ("Iterator", "filter_map") } else { ("Iterator", "flat_map") }
    } else {
        (m.of, "and_then")
    };
    let at = (tree.spans[m.recv as usize].0, tree.spans[m.recv as usize].1 | ftl_expand::BY_TOKEN);
    let help = format!("help: try replacing `map` with `{instead}` and remove the `.flatten()`");
    cx.emit(&FLATTEN, at, format!("called `map(..).flatten()` on `{of}`"), vec![(crate::NOWHERE, help)]);
}

/// Whether a function or closure gives an `Option`.
pub(super) fn returns_option(cx: &mut Cx, tree: &Tree, f: Id) -> bool {
    if let Some((_, body)) = closure(cx, tree, f) {
        return std_adt(cx, ty(tree, body)) == "Option";
    }
    match cx.kind(ty(tree, strip(tree, f))) {
        Kind::FnDef(d, _) => {
            let sig = cx.low.c.sig(d);
            std_adt(cx, sig.ret) == "Option"
        }
        Kind::FnPtr(l, ..) => cx.low.c.t.get(l).last().is_some_and(|&t| std_adt(cx, t) == "Option"),
        _ => false,
    }
}

pub(super) fn identity<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    // `a.iter().map(|x| x)` changes nothing, not even a copy.
    if !identity_of(cx, tree, m.args[0]) {
        return;
    }
    let at = after_receiver(cx, m.name_at);
    cx.emit(&IDENTITY, at, "unnecessary map of the identity function", vec![(crate::NOWHERE, format!("help: remove the call to `{}`", m.name))]);
}

pub(super) fn collect<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let t = ty(tree, m.k);
    if std_adt(cx, t) != "Result" || adt_args(cx, t).first() != Some(&ftl_types::ty::UNIT) {
        return;
    }
    if let Some(f) = inner(cx, tree, m)
        && f.is("Iterator", "map")
        && f.args.len() == 1
    {
        cx.emit(&COLLECT_UNIT, m.at, "`.map().collect()` can be replaced with `.try_for_each()`", vec![]);
    }
}

/// `x.as_ref().map(Deref::deref)` and the like, which `as_deref` says.
pub(super) fn as_deref<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    if m.args.len() != 1 || !msrv(cx, 1, 40) {
        return;
    }
    let Some(f) = inner(cx, tree, m) else { return };
    let mutable = f.name == "as_mut";
    if !(f.args.is_empty() && matches!(f.name, "as_ref" | "as_mut") && f.std && f.of == "Option" && std_adt(cx, ty(tree, f.recv)) == "Option") {
        return;
    }
    let deref = |cx: &Cx, d: u32| {
        let name = cx.name(d);
        let of = cx.name(cx.parent(d));
        matches!(name, "deref" | "deref_mut")
            || matches!(name, "as_c_str" | "as_os_str" | "as_path" | "as_str" | "as_mut_str" | "as_slice" | "as_mut_slice") && !of.is_empty()
    };
    let arg = strip(tree, m.args[0]);
    let is = if let E::Fn = tree.exprs[arg as usize].e {
        matches!(cx.kind(ty(tree, arg)), Kind::FnDef(d, _) if !std_name(cx, d).is_empty() && deref(cx, d))
    } else if let Some((pats, body)) = closure(cx, tree, arg)
        && let [p] = pats[..]
        && let Some(l) = pat_local(tree, p)
    {
        if let Some(c) = mcall(cx, tree, body) {
            // The parameter is one reference, which the method takes as it is.
            let once = matches!(cx.kind(tree.pats[p as usize].ty), Kind::Ref(_, u) if !matches!(cx.kind(u), Kind::Ref(..)));
            once && c.std && c.args.is_empty() && local(tree, c.recv) == Some(l) && deref(cx, c.d)
        } else if let E::Ref(mu, x) = tree.exprs[body as usize].e
            && mu == mutable
            && let E::Deref(y) | E::OverDeref(y) = tree.exprs[x as usize].e
            && let E::Deref(z) | E::OverDeref(z) = tree.exprs[y as usize].e
        {
            local(tree, z) == Some(l)
        } else {
            false
        }
    } else {
        false
    };
    if is {
        let hint = if mutable { "as_deref_mut" } else { "as_deref" };
        let current = if mutable { ".as_mut().map(" } else { ".as_ref().map(" };
        let msg = format!("called `{current}{})` on an `Option` value", text(cx, tree, m.args[0]));
        cx.emit(&AS_DEREF, m.at, msg, vec![(crate::NOWHERE, format!("help: consider using {hint}"))]);
    }
}

pub(super) fn map_or<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let (default, map) = (m.args[0], m.args[1]);
    let none = matches!(ctor(cx, tree, default), Some(("None", _)));
    if none {
        if m.of == "Option" {
            let help = match closure(cx, tree, map) {
                Some((_, body)) if matches!(ctor(cx, tree, body), Some(("Some", _))) => "help: consider using `map`",
                _ => "help: consider using `and_then`",
            };
            cx.emit(&OR_NONE, m.at, "called `map_or(None, ..)` on an `Option` value", vec![(crate::NOWHERE, help.into())]);
        } else if ctor_fn(cx, tree, map) == "Some" {
            cx.emit(&OR_INTO_OPTION, m.at, "called `map_or(None, Some)` on a `Result` value", vec![(crate::NOWHERE, "help: consider using `ok`".into())]);
        }
    } else if m.of == "Option"
        && matches!(ctor(cx, tree, default), Some(("Err", _)))
        && is_wrapper(cx, tree, map, "Ok")
    {
        cx.emit(&OK_OR, m.at, "this pattern reimplements `Option::ok_or`", vec![]);
    }
}
