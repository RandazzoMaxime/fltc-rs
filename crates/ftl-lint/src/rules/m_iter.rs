//! Steps of an iterator that there is a shorter one for.

use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::Kind;

use crate::rules::mutil::*;
use crate::{Cx, Group, Lint, Pass, Rule, lint, parents};
use crate::rules::m_iter_b::*;

pub(super) static FILTER_NEXT: Lint = lint("clippy::filter_next", Group::Complexity);

pub(super) static SKIP_WHILE_NEXT: Lint = lint("clippy::skip_while_next", Group::Complexity);

pub(super) static NTH_ZERO: Lint = lint("clippy::iter_nth_zero", Group::Style);

pub(super) static ITER_NTH: Lint = lint("clippy::iter_nth", Group::Style);

pub(super) static SKIP_NEXT: Lint = lint("clippy::iter_skip_next", Group::Style);

pub(super) static COUNT: Lint = lint("clippy::iter_count", Group::Complexity);

pub(super) static CLONED_COLLECT: Lint = lint("clippy::iter_cloned_collect", Group::Style);

pub(super) static NEXT_SLICE: Lint = lint("clippy::iter_next_slice", Group::Style);

pub(super) static BYTES_NTH: Lint = lint("clippy::bytes_nth", Group::Style);

pub(super) static BYTES_COUNT: Lint = lint("clippy::bytes_count_to_len", Group::Complexity);

pub(super) static GET_FIRST: Lint = lint("clippy::get_first", Group::Style);

pub(super) static GET_LAST: Lint = lint("clippy::get_last_with_len", Group::Complexity);

pub static RULES: &[Rule] = &[Rule {
    lints: &[&FILTER_NEXT, &SKIP_WHILE_NEXT, &NTH_ZERO, &ITER_NTH, &SKIP_NEXT, &COUNT, &CLONED_COLLECT, &NEXT_SLICE, &BYTES_NTH, &BYTES_COUNT, &GET_FIRST, &GET_LAST],
    pass: Pass::Body(iter),
}];

pub(super) fn iter(cx: &mut Cx, tree: &Tree) {
    let mut up = None;
    for k in 0..tree.exprs.len() as Id {
        let Some(m) = mcall(cx, tree, k) else { continue };
        match (m.of, m.name, m.args.len()) {
            ("Iterator", "next", 0) if m.std => next(cx, tree, &m, &mut up),
            ("DoubleEndedIterator", "next_back", 0) if m.std && msrv(cx, 1, 27) => filter_next(cx, tree, &m, "next_back", "rfind", "DoubleEndedIterator"),
            ("Iterator", "nth", 1) if m.std => nth(cx, tree, &m, &mut up),
            ("Iterator", "count", 0) if m.std => count(cx, tree, &m),
            ("Iterator", "collect", 0) if m.std => cloned_collect(cx, tree, &m),
            ("slice" | "VecDeque", "get" | "get_mut", 1) if m.std => get(cx, tree, &m),
            _ => {}
        }
    }
}

pub(super) fn filter_next<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>, next: &str, find: &str, of: &str) {
    if let Some(f) = inner(cx, tree, m)
        && f.is("Iterator", "filter")
        && f.args.len() == 1
    {
        cx.emit(&FILTER_NEXT, m.at, format!("called `filter(..).{next}()` on an `{of}`"), vec![(crate::NOWHERE, format!("help: use `.{find}(..)` instead"))]);
    }
}

pub(super) fn next<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>, up: &mut Option<Vec<Id>>) {
    filter_next(cx, tree, m, "next", "find", "Iterator");
    let Some(f) = inner(cx, tree, m) else { return };
    match (f.name, f.args.len()) {
        ("skip_while", 1) if f.is("Iterator", "skip_while") => {
            let help = "help: this is more succinctly expressed by calling `.find(!<p>)` instead".to_string();
            cx.emit(&SKIP_WHILE_NEXT, m.at, "called `skip_while(<p>).next()` on an `Iterator`", vec![(crate::NOWHERE, help)]);
        }
        ("skip", 1) if f.is("Iterator", "skip") => {
            // From the dot of `.skip(..)`.
            let dot = after_receiver(cx, f.name_at);
            cx.emit(&SKIP_NEXT, dot, "called `skip(..).next()` on an iterator", vec![(crate::NOWHERE, "help: use `nth` instead".into())]);
        }
        ("iter" | "iter_mut", 0) if f.is("slice", f.name) => next_slice(cx, tree, m, &f, up),
        _ => {}
    }
}

pub(super) fn in_for(tree: &Tree, k: Id, up: &mut Option<Vec<Id>>) -> bool {
    let up = up.get_or_insert_with(|| parents(tree));
    let mut x = up[k as usize];
    while x != Id::MAX {
        if matches!(tree.exprs[x as usize].e, E::For(..)) {
            return true;
        }
        x = up[x as usize];
    }
    false
}

/// Whether a value of this type can be sliced, as `derefs_to_slice` of clippy asks.
pub(super) fn may_slice(cx: &Cx, t: ftl_types::ty::Ty) -> bool {
    match cx.kind(t) {
        Kind::Slice(_) | Kind::Array(..) => true,
        Kind::Ref(_, u) => may_slice(cx, u),
        _ => match std_adt(cx, t) {
            "Vec" => true,
            "Box" => adt_args(cx, t).first().is_some_and(|&u| may_slice(cx, u)),
            _ => false,
        },
    }
}

pub(super) fn derefs_to_slice(cx: &Cx, t: ftl_types::ty::Ty) -> bool {
    match cx.kind(t) {
        Kind::Slice(_) => true,
        Kind::Ref(_, u) => may_slice(cx, u),
        _ => std_adt(cx, t) == "Box" && may_slice(cx, t),
    }
}

pub(super) fn next_slice<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>, f: &Mcall<'a>, up: &mut Option<Vec<Id>>) {
    if in_for(tree, m.k, up) {
        return;
    }
    let caller = f.recv;
    let t = ty(tree, caller);
    let method = f.name;
    if derefs_to_slice(cx, t) {
        // Only `x[n..]`, which `first` or `get(n)` replace.
        let (E::Ref(_, p) | E::OverDeref(p)) = tree.exprs[caller as usize].e else { return index_from(cx, tree, m, caller, method) };
        index_from(cx, tree, m, p, method);
    } else if std_adt(cx, t) == "Vec" || matches!(cx.kind(cx.peel(t)), Kind::Array(..)) {
        cx.emit(&NEXT_SLICE, m.at, format!("using `.{method}.next()` on an array"), vec![]);
    } else if matches!(tree.exprs[caller as usize].e, E::Index(..) | E::OverIndex(..)) {
        index_from(cx, tree, m, caller, method);
    }
}

pub(super) fn index_from(cx: &mut Cx, tree: &Tree, m: &Mcall, x: Id, method: &str) {
    let (E::Index(_, i) | E::OverIndex(_, i)) = tree.exprs[x as usize].e else { return };
    let E::Adt(d, ref fields, None) = tree.exprs[i as usize].e else { return };
    if std_name(cx, d) == "RangeFrom" && fields.len() == 1 && lit_int(tree, fields[0].1).is_some() {
        cx.emit(&NEXT_SLICE, m.at, format!("using `.{method}.next()` on a Slice without end index"), vec![]);
    }
}

pub(super) fn nth<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>, up: &mut Option<Vec<Id>>) {
    let f = inner(cx, tree, m);
    let arg = m.args[0];
    if let Some(f) = &f {
        if f.args.is_empty() && f.is("str", "bytes") {
            let caller = match peeled(cx, ty(tree, f.recv)) {
                "str" => "str",
                "String" => "String",
                _ => return,
            };
            // `.nth(n).unwrap()` is an index.
            let up = up.get_or_insert_with(|| parents(tree));
            let parent = up[m.k as usize];
            let unwrap = (parent != Id::MAX).then(|| mcall(cx, tree, parent)).flatten().filter(|p| p.name == "unwrap" && p.recv == m.k);
            return match unwrap {
                Some(p) => cx.emit(&BYTES_NTH, p.at, format!("called `.bytes().nth().unwrap()` on a `{caller}`"), vec![]),
                None => cx.emit(&BYTES_NTH, m.at, format!("called `.bytes().nth()` on a `{caller}`"), vec![]),
            };
        }
        if matches!(f.name, "iter" | "iter_mut") && f.args.is_empty() {
            let t = cx.peel(ty(tree, f.recv));
            let caller = match std_adt(cx, t) {
                "Vec" => Some("`Vec`"),
                "VecDeque" => Some("`VecDeque`"),
                // With the step that the call adds.
                _ => (f.is_of(&["slice"])).then_some("slice"),
            };
            if let Some(caller) = caller {
                return cx.emit(&ITER_NTH, m.at, format!("called `.{}().nth()` on a {caller}", f.name), vec![]);
            }
        }
    }
    let zero = lit_int(tree, arg) == Some(0) || matches!(tree.exprs[arg as usize].e, E::Const(d, _) if const_is_zero(cx, d));
    // In `Iterator::next`, `nth(0)` of another is all there is.
    let in_next = cx.name(cx.d) == "next";
    if zero && !in_next {
        cx.emit(&NTH_ZERO, m.at, "called `.nth(0)` on a `std::iter::Iterator`, when `.next()` is equivalent", vec![]);
    }
}

/// Whether a constant of the workspace is written as `0`.
pub(super) fn const_is_zero(cx: &Cx, d: u32) -> bool {
    let def = cx.def(d);
    let ast = cx.ast(def.ast);
    let mut zero = false;
    crate::syntax::walk(ast, def.node, &mut |x| {
        let n = ast.nodes[x as usize];
        zero |= n.kind == ftl_syntax::Kind::Const && crate::syntax::snippet(cx.low.c.r.s, def.ast, x).ends_with("= 0;");
        true
    });
    zero
}

pub(super) fn count<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let Some(f) = inner(cx, tree, m) else { return };
    if f.name == "bytes" && f.is("str", "bytes") {
        if matches!(peeled(cx, ty(tree, f.recv)), "str" | "String") {
            cx.emit(&BYTES_COUNT, m.at, "using long and hard to read `.bytes().count()`", vec![(crate::NOWHERE, "help: consider calling `.len()` instead".into())]);
        }
        return;
    }
    if !matches!(f.name, "iter" | "iter_mut" | "into_iter") || !f.args.is_empty() {
        return;
    }
    let t = ty(tree, f.recv);
    let caller = if derefs_to_slice(cx, t) {
        "slice"
    } else {
        match std_adt(cx, t) {
            n @ ("Vec" | "VecDeque" | "HashSet" | "HashMap" | "BTreeMap" | "BTreeSet" | "LinkedList" | "BinaryHeap") => n,
            _ => return,
        }
    };
    cx.emit(&COUNT, m.at, format!("called `.{}().count()` on a `{caller}`", f.name), vec![]);
}
