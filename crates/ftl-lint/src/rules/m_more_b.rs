//! More of `m_more`.


use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, P, Tree};
use ftl_types::ty::Kind;

use crate::rules::mutil::*;
use crate::{Cx, MethodOf};
use crate::rules::m_more::*;

/// `unwrap_or(String::new())`, `or_insert_with(Vec::default)`.
pub(super) fn or_default(cx: &mut Cx, tree: &Tree, m: &Mcall) {
    if !certain(cx, tree, m.recv, 0) {
        return;
    }
    let calls = matches!(m.name, "unwrap_or" | "or_insert");
    let arg = m.args[0];
    // `|| "".to_string()` is what `String` has as its default.
    let empty = !calls
        && closure(cx, tree, arg).is_some_and(|(p, body)| {
            p.is_empty() && mcall_any(cx, tree, peel_block(tree, body)).is_some_and(|c| {
                matches!(c.name, "to_string" | "to_owned" | "into") && lit_str(tree, c.recv).is_some_and(|s| s.is_empty()) && std_adt(cx, ty(tree, c.k)) == "String"
            })
        });
    if empty {
        let msg = format!("use of `{}` to construct default value", m.name);
        let method = if m.name.starts_with("unwrap") { "unwrap_or_default" } else { "or_default" };
        cx.emit(&UNWRAP_OR_DEFAULT, m.at, msg, help(&format!("try `{method}`")));
        return;
    }
    let arg = if calls { peel_block(tree, arg) } else { arg };
    let d = if calls {
        match path_call(cx, tree, arg) {
            Some((d, [])) => d,
            _ => return,
        }
    } else {
        let f = strip(tree, arg);
        match (&tree.exprs[f as usize].e, cx.kind(ty(tree, f))) {
            (E::Fn, Kind::FnDef(d, _)) => d,
            (E::Closure(_), _) => match closure(cx, tree, f) {
                Some((p, body)) if p.is_empty() => match path_call(cx, tree, peel_block(tree, body)) {
                    Some((d, [])) => d,
                    _ => return,
                },
                _ => return,
            },
            _ => return,
        }
    };
    let name = cx.name(d);
    let parent = cx.parent(d);
    let is_default = name == "default" && (cx.name(parent) == "Default" || matches!(cx.method_of(d), Some(MethodOf::Trait("Default", _))));
    // What is made: `new` of a type of the library whose `default` does the same.
    let mut t = ty(tree, m.k);
    if let Kind::Ref(_, u) = cx.kind(t) {
        t = u;
    }
    let is_new = name == "new" && std_name(cx, d) == "new" && !std_adt(cx, t).is_empty();
    if !is_default && !is_new || !implements(cx, t, &["core", "default", "Default"]) {
        return;
    }
    if m.of == "Result" && !msrv(cx, 1, 16) {
        return;
    }
    let method = if m.name.starts_with("unwrap") { "unwrap_or_default" } else { "or_default" };
    let msg = format!("use of `{}` to construct default value", m.name);
    cx.emit(&UNWRAP_OR_DEFAULT, m.at, msg, help(&format!("try `{method}`")));
}

pub(super) fn map_clone(cx: &mut Cx, tree: &Tree, m: &Mcall) {
    let recv = ty(tree, m.recv);
    let recv = cx.peel(recv);
    if m.of == "Option" && (std_adt(cx, recv) != "Option" || mcall_any(cx, tree, m.recv).is_some_and(|c| c.name == "as_ref")) {
        return;
    }
    let explicit = |cx: &mut Cx, copy: bool| {
        let (msg, method) = if copy && msrv(cx, 1, 36) {
            ("you are using an explicit closure for copying elements", "copied")
        } else {
            ("you are using an explicit closure for cloning elements", "cloned")
        };
        cx.emit(&MAP_CLONE, m.at, msg, help(&format!("consider calling the dedicated `{method}` method")));
    };
    let f = strip(tree, m.args[0]);
    if matches!(tree.exprs[f as usize].e, E::Fn) {
        // `map(Clone::clone)` over references.
        if let Kind::FnDef(d, _) = cx.kind(ty(tree, f))
            && std_name(cx, d) == "clone"
            && cx.name(cx.parent(d)) == "Clone"
            && m.of == "Option"
            && let Some(&item) = adt_args(cx, recv).first()
            && let Kind::Ref(false, item) = cx.kind(item)
            && !matches!(std_adt(cx, item), "Arc" | "Rc" | "Weak")
        {
            let copy = is_copy(cx, item);
            let method = if copy { "copied" } else { "cloned" };
            cx.emit(&MAP_CLONE, m.at, "you are explicitly cloning with `.map()`", help(&format!("consider calling the dedicated `{method}` method")));
        }
        return;
    }
    let Some((pats, body)) = closure(cx, tree, m.args[0]) else { return };
    let [p] = pats[..] else { return };
    let body = peel_block(tree, body);
    match tree.pats[p as usize].p {
        // `|&x| x`.
        P::Deref(q) => {
            let (a, node) = tree.pat_spans[p as usize];
            if crate::syntax::snippet(cx.low.c.r.s, a, node).starts_with("&mut") {
                return;
            }
            if let Some(l) = pat_local(tree, q)
                && matches!(tree.exprs[body as usize].e, E::Local(n) if n == l)
                && matches!(tree.pats[q as usize].p, P::Bind(_, ftl_types::tree::By::Value, _))
            {
                explicit(cx, true);
            }
        }
        _ => {
            let Some(l) = pat_local(tree, p) else { return };
            let is = |x: Id| matches!(tree.exprs[x as usize].e, E::Local(n) if n == l);
            // `|x| *x`.
            if let E::Deref(y) = tree.exprs[body as usize].e
                && is(y)
                && matches!(cx.kind(ty(tree, y)), Kind::Ref(false, _))
            {
                explicit(cx, true);
                return;
            }
            // `|x| String::clone(x)`.
            if let Some((d, args)) = path_call(cx, tree, body)
                && node_kind(cx, tree.spans[body as usize]) == K::Call
                && args.len() == 1
                && is(args[0])
                && std_name(cx, d) == "clone"
                && let Kind::Ref(false, u) = cx.kind(ty(tree, args[0]))
                && !matches!(std_adt(cx, u), "Arc" | "Rc" | "Weak")
            {
                let copy = is_copy(cx, u);
                explicit(cx, copy);
                return;
            }
            let Some(c) = mcall_any(cx, tree, body) else { return };
            let (a, node) = tree.spans[body as usize];
            if crate::syntax::snippet(cx.low.c.r.s, a, node).starts_with(['(', '*', '&']) {
                return;
            }
            // Not through a `Deref` of its own.
            let (passed, got) = (ty(tree, c.recv_raw), ty(tree, c.recv));
            if cx.peel(passed) != cx.peel(got) {
                return;
            }
            if c.of != "Clone" || c.name != "clone" || !c.std || !c.args.is_empty() || !is(c.recv) {
                return;
            }
            // Only where the reference is not the result of a dereference of the element.
            if !matches!(tree.exprs[c.recv_raw as usize].e, E::Local(_)) && !matches!(tree.exprs[c.recv_raw as usize].e, E::Ref(_, _) | E::Deref(_)) {
                return;
            }
            match cx.kind(ty(tree, c.recv)) {
                Kind::Ref(false, u) => {
                    let copy = is_copy(cx, u);
                    if !matches!(cx.kind(u), Kind::Ref(..)) || copy {
                        explicit(cx, copy);
                    }
                }
                Kind::Ref(true, _) => {}
                _ => {
                    let at = after_receiver(cx, m.name_at);
                    cx.emit(&MAP_CLONE, at, "you are needlessly cloning iterator elements", help("remove the `map` call"));
                }
            }
        }
    }
}

pub(super) fn kv_map(cx: &mut Cx, tree: &Tree, m: &Mcall) {
    let Some(iter) = mcall(cx, tree, m.recv) else { return };
    if !matches!(iter.name, "iter" | "into_iter") || !iter.args.is_empty() {
        return;
    }
    let map = cx.peel(ty(tree, iter.recv));
    if !matches!(std_adt(cx, map), "HashMap" | "BTreeMap") || iter.name == "into_iter" && !msrv(cx, 1, 54) {
        return;
    }
    let Some((pats, body)) = closure(cx, tree, m.args[0]) else { return };
    let [p] = pats[..] else { return };
    let P::Tuple(ref parts) = tree.pats[p as usize].p else { return };
    let [key, value] = parts[..] else { return };
    let unused = |cx: &mut Cx, q: ftl_types::tree::Pid| match tree.pats[q as usize].p {
        P::Wild => true,
        P::Bind(l, _, None) => {
            let (a, node) = tree.pat_spans[q as usize];
            crate::syntax::snippet(cx.low.c.r.s, a, node).starts_with('_') && !uses_local(cx, tree, body, l)
        }
        _ => false,
    };
    let bound = |q: ftl_types::tree::Pid| matches!(tree.pats[q as usize].p, P::Bind(_, _, None));
    let what = if bound(value.1) && unused(cx, key.1) {
        "value"
    } else if bound(key.1) && unused(cx, value.1) {
        "key"
    } else {
        return;
    };
    let into = if iter.name == "into_iter" { "into_" } else { "" };
    cx.emit(&KV_MAP, m.at, format!("iterating on a map's {what}s"), help(&format!("try `{into}{what}s()`")));
}

/// The method that a function or a closure calls on its argument.
pub(super) fn method_of_arg<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, x: Id) -> Option<&'a str> {
    let f = strip(tree, x);
    if let (E::Fn, Kind::FnDef(d, _)) = (&tree.exprs[f as usize].e, cx.kind(ty(tree, f))) {
        let name = std_name(cx, d);
        return (!name.is_empty()).then_some(name);
    }
    let (pats, body) = closure(cx, tree, x)?;
    let [p] = pats[..] else { return None };
    let under = match tree.pats[p as usize].p {
        P::Deref(q) => q,
        _ => p,
    };
    let l = pat_local(tree, under)?;
    let c = mcall_any(cx, tree, peel_block(tree, body))?;
    let is = matches!(tree.exprs[c.recv as usize].e, E::Local(n) if n == l);
    (is && c.std && c.args.is_empty()).then_some(c.name)
}

pub static RULES: &[crate::Rule] = &[];
