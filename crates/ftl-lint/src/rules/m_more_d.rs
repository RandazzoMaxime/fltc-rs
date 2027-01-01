//! More of `m_more`.


use ftl_types::tree::{E, Tree};
use ftl_types::ty::Kind;

use crate::rules::mutil::*;
use crate::Cx;
use crate::rules::m_more::*;
use crate::rules::m_more_b::*;

pub(super) fn lines(cx: &mut Cx, tree: &Tree, m: &Mcall) {
    let t = ty(tree, m.recv);
    if std_adt(cx, t) != "Lines" || !matches!(cx.kind(t), Kind::Adt(d, _) if cx.crate_of(d) != "core") || !msrv(cx, 1, 57) {
        return;
    }
    let fits = match (m.name, m.args.first()) {
        ("flatten", None) => true,
        ("filter_map" | "flat_map", Some(&f)) => method_of_arg(cx, tree, f) == Some("ok"),
        _ => false,
    };
    if fits {
        let at = m.name_at;
        let msg = format!("`{}()` will run forever if the iterator repeatedly produces an `Err`", m.name);
        cx.emit(&LINES, at, msg, help("replace with `map_while(Result::ok)`"));
    }
}

pub(super) fn pointer(cx: &mut Cx, tree: &Tree, m: &Mcall) {
    let t = ty(tree, m.recv);
    let t = cx.peel(t);
    let pointee = match cx.kind(t) {
        Kind::Ptr(_, u) => u,
        Kind::Adt(_, args) if std_adt(cx, t) == "NonNull" => match cx.low.c.t.get(args).first() {
            Some(&u) => u,
            None => return,
        },
        _ => return,
    };
    let unit = matches!(cx.kind(pointee), Kind::Tuple(l) if cx.low.c.t.get(l).is_empty());
    if unit {
        cx.emit(&ZST, m.at, "offset calculation on zero-sized value", vec![]);
    }
    if matches!(m.name, "offset" | "wrapping_offset")
        && let E::Cast(y) = tree.exprs[m.args[0] as usize].e
        && matches!(cx.kind(ty(tree, y)), Kind::Prim(p) if ftl_resolve::PRIMITIVES[p as usize] == "usize")
        && msrv(cx, 1, 26)
    {
        let msg = format!("use of `{}` with a `usize` cast to an `isize`", m.name);
        let other = if m.name == "offset" { "add" } else { "wrapping_add" };
        cx.emit(&OFFSET_CAST, m.at, msg, help(&format!("use `{other}` instead")));
    }
}

pub static RULES: &[crate::Rule] = &[];
