//! More of `m_strict`.


use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::Kind;

use crate::rules::mutil::*;
use crate::{Cx, NOWHERE};
use crate::rules::m_strict::*;

/// What an iterator of the standard library gives, where its type or the call that makes it says so.
pub(super) fn yields<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, x: Id, depth: u32) -> Option<ftl_types::ty::Ty> {
    let x = strip(tree, x);
    if let Some(c) = mcall_any(cx, tree, x)
        && c.std
    {
        match c.name {
            "map" => return closure(cx, tree, *c.args.first()?).map(|(_, b)| ty(tree, b)),
            "filter" | "skip" | "take" | "rev" | "chain" | "skip_while" | "take_while" | "step_by" | "inspect" | "fuse" | "peekable" if depth < 8 => {
                return yields(cx, tree, c.recv, depth + 1);
            }
            _ => {}
        }
    }
    let t = ty(tree, x);
    let t = cx.peel(t);
    let args = adt_args(cx, t);
    match std_adt(cx, t) {
        "Values" => args.get(1).map(|&v| cx.low.c.t.make(Kind::Ref(false, v))),
        name @ ("Iter" | "Keys" | "Difference" | "Intersection" | "Union") if !name.is_empty() => {
            args.first().map(|&v| cx.low.c.t.make(Kind::Ref(false, v)))
        }
        "IntoIter" => args.first().copied(),
        _ => None,
    }
}

pub(super) fn flat_option(cx: &mut Cx, tree: &Tree, m: &Mcall) {
    let f = strip(tree, m.args[0]);
    let out = match cx.kind(ty(tree, f)) {
        Kind::Closure(..) => closure(cx, tree, f).map(|(_, b)| ty(tree, b)),
        Kind::FnDef(d, args) => {
            let out = cx.low.c.sig(d).ret;
            Some(cx.low.c.t.subst(out, args))
        }
        _ => None,
    };
    if out.is_some_and(|t| std_adt(cx, t) == "Option") {
        cx.emit(&FLAT_OPTION, m.name_at, "used `flat_map` where `filter_map` could be used instead", help("try"));
    }
}

pub(super) fn extension(cx: &mut Cx, tree: &Tree, m: &Mcall) {
    let Some(s) = lit_str(tree, m.args[0]) else { return };
    let Some(rest) = s.strip_prefix(b".") else { return };
    let one = |f: fn(&u8) -> bool| rest.iter().all(|c| f(c) || c.is_ascii_digit());
    if !(2..=6).contains(&s.len()) || !(one(u8::is_ascii_uppercase) || one(u8::is_ascii_lowercase)) || rest.iter().all(u8::is_ascii_digit) {
        return;
    }
    let lowered = mcall_any(cx, tree, m.recv).is_some_and(|c| matches!(c.name, "to_lowercase" | "to_uppercase" | "to_ascii_lowercase" | "to_ascii_uppercase"));
    if !lowered {
        cx.emit(&EXTENSION, m.at, "case-sensitive file extension comparison", help("consider using a case-insensitive comparison instead"));
    }
}

/// Whether what a closure gives is a `format!` that is written there: only closing braces follow it.
fn ends_in_format(text: &str) -> bool {
    let Some(at) = text.rfind("format!(") else { return false };
    let mut depth = 0;
    for (k, c) in text[at..].char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return text[at + k + 1..].chars().all(|c| c == '}' || c.is_whitespace());
                }
            }
            _ => {}
        }
    }
    false
}

pub(super) fn format_collect<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    if std_adt(cx, ty(tree, m.k)) != "String" {
        return;
    }
    let Some(map) = inner(cx, tree, m) else { return };
    if !map.is("Iterator", "map") {
        return;
    }
    let Some((_, body)) = closure(cx, tree, map.args[0]) else { return };
    let mut formats = false;
    each(cx, tree, body, &mut |x| formats |= matches!(tree.exprs[x as usize].e, E::Format(_)));
    // The span of the closure ends at the name of a macro: the text of the whole `map(..)` is read.
    let (a, node) = map.at;
    let text = crate::syntax::snippet(cx.low.c.r.s, a, node);
    if formats && text.strip_suffix(')').is_some_and(ends_in_format) {
        let notes = vec![
            (NOWHERE, "help: ... and use the `write!` macro here".into()),
            (NOWHERE, "note: this can be written more efficiently by appending to a `String` directly".into()),
        ];
        cx.emit(&FORMAT, m.at, "use of `format!` to build up a string from an iterator", notes);
    }
}

pub(super) fn stable_sort(cx: &mut Cx, tree: &Tree, m: &Mcall) {
    let t = ty(tree, m.recv);
    let t = cx.peel(t);
    let item = match cx.kind(t) {
        Kind::Slice(u) | Kind::Array(u, _) => u,
        _ if std_adt(cx, t) == "Vec" => match adt_args(cx, t).first() {
            Some(&u) => u,
            None => return,
        },
        _ => return,
    };
    if !primitive(cx, item) {
        return;
    }
    let shown = cx.low.c.show(item);
    cx.emit(&STABLE, m.at, format!("used `sort` on primitive type `{shown}`"), vec![(NOWHERE, "note: an unstable sort typically performs faster without any observable difference for this data type".into())]);
}

/// A primitive, or arrays and tuples of them.
pub(super) fn primitive(cx: &mut Cx, t: ftl_types::ty::Ty) -> bool {
    match cx.kind(t) {
        Kind::Prim(_) => true,
        Kind::Ref(_, u) => primitive(cx, u),
        Kind::Array(u, _) => primitive(cx, u),
        Kind::Tuple(l) => {
            let l = cx.low.c.t.get(l).to_vec();
            l.into_iter().all(|u| primitive(cx, u))
        }
        _ => false,
    }
}

pub(super) fn implicit_clone(cx: &mut Cx, tree: &Tree, m: &Mcall) {
    let fits = match m.name {
        "to_owned" => m.of == "ToOwned",
        "to_string" => m.of == "ToString",
        "to_vec" => m.of == "slice",
        "to_path_buf" => m.of == "Path",
        _ => m.of == "OsStr",
    };
    if !fits {
        return;
    }
    let out = ty(tree, m.k);
    let mut given = ty(tree, m.recv);
    let mut refs = 0;
    while let Kind::Ref(_, u) = cx.kind(given) {
        given = u;
        refs += 1;
    }
    if std_adt(cx, given) == "Cow" || refs > 0 && m.name == "to_owned" || given != out || !matches!(cx.kind(given), Kind::Adt(..)) {
        return;
    }
    if !implements(cx, out, &["core", "clone", "Clone"]) {
        return;
    }
    let name = match cx.kind(given) {
        Kind::Adt(d, _) => cx.name(d),
        _ => return,
    };
    let msg = format!("implicitly cloning a `{name}` by calling `{}` on its dereferenced type", m.name);
    cx.emit(&IMPLICIT, m.at, msg, help("consider using `.clone()`"));
}

pub static RULES: &[crate::Rule] = &[];
