//! More of `m_option`.


use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::{BOOL, Kind};

use crate::rules::mutil::*;
use crate::{Cx, MethodOf, parents};
use crate::rules::m_option::*;

/// How many references are around a type, and what is in them.
pub(super) fn depth(cx: &Cx, mut t: ftl_types::ty::Ty) -> (ftl_types::ty::Ty, u32) {
    let mut n = 0;
    while let Kind::Ref(_, u) = cx.kind(t) {
        (t, n) = (u, n + 1);
    }
    (t, n)
}

pub(super) fn parent_call<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, k: Id, up: &mut Option<Vec<Id>>) -> (Id, Option<Mcall<'a>>) {
    let up = up.get_or_insert_with(|| parents(tree));
    let mut p = up[k as usize];
    // Through the references that are added.
    while p != Id::MAX && tree.spans[p as usize] == tree.spans[k as usize] {
        p = up[p as usize];
    }
    let call = (p != Id::MAX).then(|| mcall_any(cx, tree, p)).flatten();
    (p, call)
}

pub(super) fn as_ref<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>, up: &mut Option<Vec<Id>>) {
    let (result, outer) = depth(cx, ty(tree, m.k));
    let (given, inner) = depth(cx, ty(tree, m.recv));
    if result != given || inner < outer {
        return;
    }
    // Before another call, the reference may be what picks the method.
    let (p, call) = parent_call(cx, tree, m.k, up);
    if call.is_some_and(|c| strip(tree, c.recv_raw) == m.k) {
        return;
    }
    _ = p;
    if inner != outer && tree.exprs.iter().any(|x| matches!(x.e, E::Closure(n) if peel_block(tree, cx.low.c.closures[n as usize].body) == m.k)) {
        return;
    }
    cx.emit(&ASREF, m.at, format!("this call to `{}` does nothing", m.name), vec![]);
}

/// `o.as_ref().map(Clone::clone)`, which is `o.clone()`.
pub(super) fn as_ref_clone<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>, up: &mut Option<Vec<Id>>) {
    let (_, Some(p)) = parent_call(cx, tree, m.k, up) else { return };
    if !(p.is("Option", "map") || p.is("Result", "map")) || p.args.len() != 1 || strip(tree, p.recv_raw) != m.k {
        return;
    }
    let element = |cx: &Cx, t| adt_args(cx, cx.peel(t)).first().map(|&u| cx.peel(u));
    let (from, to) = (element(cx, ty(tree, m.recv)), element(cx, ty(tree, m.k)));
    if from.is_none() || from != to || !calls_clone(cx, tree, p.args[0]) {
        return;
    }
    // `Rc` and `Arc` are cloned as functions.
    if from.is_some_and(|t| matches!(std_adt(cx, t), "Rc" | "Arc" | "Weak")) {
        return;
    }
    let t = cx.peel(ty(tree, m.recv));
    if implements(cx, t, &["core", "clone", "Clone"]) {
        cx.emit(&ASREF, m.name_at, format!("this call to `{}.map(...)` does nothing", m.name), vec![]);
    }
}

pub(super) fn calls_clone(cx: &mut Cx, tree: &Tree, x: Id) -> bool {
    let is_clone = |cx: &mut Cx, d: u32| cx.name(d) == "clone" && matches!(cx.method_of(d), Some(MethodOf::Trait("Clone", _)));
    let x = strip(tree, x);
    if let E::Fn = tree.exprs[x as usize].e {
        return matches!(cx.kind(ty(tree, x)), Kind::FnDef(d, _) if is_clone(cx, d));
    }
    let Some((pats, body)) = closure(cx, tree, x) else { return false };
    let [p] = pats[..] else { return false };
    // `|&x| x.clone()` as well.
    let p = match tree.pats[p as usize].p {
        ftl_types::tree::P::Deref(q) => q,
        _ => p,
    };
    let Some(l) = pat_local(tree, p) else { return false };
    let E::Call(f, ref args) = tree.exprs[body as usize].e else { return false };
    args.len() == 1 && cx.called(tree, f).is_some_and(|d| is_clone(cx, d)) && local(tree, args[0]) == Some(l)
}

pub(super) fn into_iter_ref<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let t = ty(tree, m.recv_raw);
    let Kind::Ref(mutable, u) = cx.kind(t) else { return };
    let u = cx.peel(u);
    let what = match cx.kind(u) {
        Kind::Array(..) => "array",
        Kind::Slice(_) => "slice",
        _ => match std_adt(cx, u) {
            n @ ("Vec" | "PathBuf" | "Option" | "Result" | "HashMap" | "HashSet" | "BTreeMap" | "BTreeSet" | "BinaryHeap" | "LinkedList" | "VecDeque") => n,
            _ if kind_name(cx, u) == "Path" => "Path",
            _ => return,
        },
    };
    let method = if mutable { "iter_mut" } else { "iter" };
    let msg = format!("this `.into_iter()` call is equivalent to `.{method}()` and will not consume the `{what}`");
    cx.emit(&INTO_ITER_REF, m.name_at, msg, vec![(crate::NOWHERE, format!("help: call directly `{method}`"))]);
}

/// `b.then(..).unwrap_or(..)`, which is `if b { .. } else { .. }`.
pub(super) fn obfuscated<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>, up: &mut Option<Vec<Id>>) {
    let Some(f) = inner(cx, tree, m) else { return };
    if !(f.std && f.of == "bool" && matches!(f.name, "then" | "then_some") && f.args.len() == 1) || ty(tree, f.recv) != BOOL {
        return;
    }
    if f.name == "then" && closure(cx, tree, f.args[0]).is_none() {
        return;
    }
    if m.name == "unwrap_or_else" {
        let arg = strip(tree, m.args[0]);
        if closure(cx, tree, arg).is_none() && !matches!(tree.exprs[arg as usize].e, E::Fn) {
            return;
        }
    }
    _ = up;
    cx.emit(&OBFUSCATED, m.at, "this method chain can be written more clearly with `if .. else ..`", vec![]);
}

pub static RULES: &[crate::Rule] = &[];
