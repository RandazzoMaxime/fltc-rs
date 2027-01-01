//! More of `m_iter`.


use ftl_types::tree::{E, Tree};
use ftl_types::ty::Kind;

use crate::rules::mutil::*;
use crate::Cx;
use crate::rules::m_iter::*;

pub(super) fn cloned_collect<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let Some(c) = inner(cx, tree, m) else { return };
    if !(c.args.is_empty() && matches!(c.name, "cloned" | "copied") && c.is("Iterator", c.name)) {
        return;
    }
    let Some(i) = mcall_any(cx, tree, c.recv) else { return };
    if !(i.name == "iter" && i.args.is_empty() && may_slice(cx, ty(tree, i.recv))) {
        return;
    }
    let vec = ty(tree, m.k);
    if std_adt(cx, vec) != "Vec" || !i.is("slice", "iter") {
        return;
    }
    // The elements are collected as they are.
    let element = adt_args(cx, vec).first().copied();
    let mut t = cx.peel(ty(tree, i.recv));
    let item = loop {
        match cx.kind(t) {
            Kind::Slice(u) | Kind::Array(u, _) => break Some(u),
            _ => match adt_args(cx, t).first() {
                Some(&u) if std_adt(cx, t) == "Box" => t = u,
                Some(&u) if std_adt(cx, t) == "Vec" => break Some(u),
                _ => break None,
            },
        }
    };
    if item.is_some() && item == element {
        let dot = after_receiver(cx, i.name_at);
        cx.emit(&CLONED_COLLECT, dot, format!("called `.iter().{}().collect()` on a slice to create a `Vec`", c.name), vec![]);
    }
}

pub(super) fn get<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let arg = m.args[0];
    let deque = m.of == "VecDeque";
    if lit_int(tree, arg) == Some(0) && text(cx, tree, arg).starts_with('0') {
        let suffix = if m.name == "get_mut" { "_mut" } else { "" };
        let name = text(cx, tree, m.recv);
        cx.emit(&GET_FIRST, m.at, format!("accessing first element with `{name}.get{suffix}(0)`"), vec![]);
    }
    if let E::Bin(ftl_syntax::Kind::Sub, len, one) = tree.exprs[arg as usize].e
        && m.name == "get"
        && lit_int(tree, one) == Some(1)
        && let Some(len) = mcall(cx, tree, len)
        && len.name == "len"
        && len.args.is_empty()
        && same(cx, tree, m.recv, len.recv)
        && pure(cx, tree, m.recv)
        && (deque || m.of == "slice")
    {
        let name = text(cx, tree, m.recv);
        cx.emit(&GET_LAST, m.at, format!("accessing last element with `{name}.get({name}.len() - 1)`"), vec![]);
    }
}

pub static RULES: &[crate::Rule] = &[];
