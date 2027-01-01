//! Chains of methods that have a shorter or a safer one.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::Kind;

use crate::rules::mutil::*;
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};
use crate::rules::m_more_b::*;
use crate::rules::m_more_c::*;
use crate::rules::m_more_d::*;

pub(super) static UNWRAP_OR_DEFAULT: Lint = lint("clippy::unwrap_or_default", Group::Style);

pub(super) static MAP_CLONE: Lint = lint("clippy::map_clone", Group::Style);

pub(super) static KV_MAP: Lint = lint("clippy::iter_kv_map", Group::Complexity);

pub(super) static OPTION_FILTER: Lint = lint("clippy::option_filter_map", Group::Complexity);

pub(super) static RESULT_FILTER: Lint = lint("clippy::result_filter_map", Group::Complexity);

pub(super) static FILTER_MAP: Lint = lint("clippy::manual_filter_map", Group::Complexity);

pub(super) static FIND_MAP: Lint = lint("clippy::manual_find_map", Group::Complexity);

pub(super) static OPTION_ELSE: Lint = lint("clippy::unnecessary_option_map_or_else", Group::Suspicious);

pub(super) static RESULT_ELSE: Lint = lint("clippy::unnecessary_result_map_or_else", Group::Suspicious);

pub(super) static PATH_EXT: Lint = lint("clippy::path_ends_with_ext", Group::Suspicious);

pub(super) static FROM_UTF8: Lint = lint("clippy::string_from_utf8_as_bytes", Group::Complexity);

pub(super) static TYPE_ID: Lint = lint("clippy::type_id_on_box", Group::Suspicious);

pub(super) static CLEAR: Lint = lint("clippy::manual_clear", Group::Perf);

pub(super) static BOOL_THEN: Lint = lint("clippy::filter_map_bool_then", Group::Style);

pub(super) static OPTION_ZIP: Lint = lint("clippy::manual_option_zip", Group::Complexity);

pub(super) static BOUNDS: Lint = lint("clippy::iter_out_of_bounds", Group::Suspicious);

pub(super) static LINES: Lint = lint("clippy::lines_filter_map_ok", Group::Suspicious);

pub(super) static LAST: Lint = lint("clippy::double_ended_iterator_last", Group::Perf);

pub(super) static ZST: Lint = lint("clippy::zst_offset", Group::Correctness);

pub(super) static OFFSET_CAST: Lint = lint("clippy::ptr_offset_with_cast", Group::Complexity);

pub(super) static UNBUFFERED: Lint = lint("clippy::unbuffered_bytes", Group::Perf);

pub static RULES: &[Rule] = &[Rule {
    lints: &[
        &UNWRAP_OR_DEFAULT,
        &MAP_CLONE,
        &KV_MAP,
        &OPTION_FILTER,
        &RESULT_FILTER,
        &FILTER_MAP,
        &FIND_MAP,
        &OPTION_ELSE,
        &RESULT_ELSE,
        &PATH_EXT,
        &FROM_UTF8,
        &TYPE_ID,
        &CLEAR,
        &BOOL_THEN,
        &OPTION_ZIP,
        &BOUNDS,
        &LINES,
        &LAST,
        &ZST,
        &OFFSET_CAST,
        &UNBUFFERED,
    ],
    pass: Pass::Body(more),
}];

pub(super) fn help(text: &str) -> Vec<((u32, u32), String)> {
    vec![(NOWHERE, format!("help: {text}"))]
}

pub(super) fn more(cx: &mut Cx, tree: &Tree) {
    for k in 0..tree.exprs.len() as Id {
        from_utf8(cx, tree, k);
        let Some(m) = mcall(cx, tree, k) else { continue };
        if !m.std {
            continue;
        }
        let n = m.args.len();
        match (m.of, m.name, n) {
            ("Option" | "Result", "unwrap_or" | "unwrap_or_else", 1) => or_default(cx, tree, &m),
            ("HashMap" | "BTreeMap" | "Entry", "or_insert" | "or_insert_with", 1) => or_default(cx, tree, &m),
            ("Iterator" | "Option", "map", 1) => map_clone(cx, tree, &m),
            ("Option" | "Result", "map_or_else", 2) => {
                let receiver = ty(tree, m.recv);
                let receiver = cx.peel(receiver);
                let item = adt_args(cx, receiver).first().copied();
                let coerces = closure(cx, tree, m.args[0]).is_some_and(|(_, b)| matches!(tree.exprs[b as usize].e, E::Coerce(_) | E::OverDeref(_)));
                if (is_identity(cx, tree, m.args[1]) || through_a_let(cx, tree, m.args[1])) && std_adt(cx, receiver) == m.of && item == Some(ty(tree, m.k)) && !coerces && !tree.exprs.iter().any(|x| matches!(x.e, E::Coerce(y) | E::OverDeref(y) | E::Deref(y) if y == m.k)) {
                    let lint = if m.of == "Option" { &OPTION_ELSE } else { &RESULT_ELSE };
                    let msg = format!("unused \"map closure\" when calling `{}::map_or_else` value", m.of);
                    cx.emit(lint, m.at, msg, help("consider using `unwrap_or_else`"));
                }
            }
            ("Path", "ends_with", 1) => path_ends_with(cx, tree, &m),
            ("Any", "type_id", 0) => type_id_on_box(cx, tree, &m),
            ("Vec" | "VecDeque" | "String" | "OsString", "truncate", 1) if lit_int(tree, m.args[0]) == Some(0) => {
                cx.emit(&CLEAR, m.at, "truncating to zero length", help("use `clear()` instead"));
            }
            ("Iterator", "filter_map", 1) => bool_then(cx, tree, &m),
            ("Option", "and_then", 1) => option_zip(cx, tree, &m),
            ("Iterator", "skip" | "take", 1) => out_of_bounds(cx, tree, &m),
            ("Iterator", "last", 0) => last(cx, tree, &m),
            ("Read", "bytes", 0) => {
                let t = ty(tree, m.recv);
                let t = match cx.kind(t) {
                    Kind::Ref(_, u) => u,
                    _ => t,
                };
                // `&[u8]` is buffered itself, not what it points to.
                let whole = ty(tree, m.recv_raw);
                let buffered = |cx: &mut Cx, t| implements(cx, t, &["alloc", "buf_read", "BufRead"]);
                if !matches!(cx.kind(t), Kind::Param(..)) && !buffered(cx, t) && !buffered(cx, whole) && !buffered(cx, ty(tree, m.recv)) {
                    let text = "calling .bytes() is very inefficient when data is not in memory";
                    cx.emit(&UNBUFFERED, m.at, text, help("consider using `BufReader`"));
                }
            }
            _ => {}
        }
        if matches!((m.of, m.name), ("Iterator", "flatten" | "filter_map" | "flat_map")) {
            lines(cx, tree, &m);
        }
        if matches!(m.of, "Iterator" | "Option") && m.name == "map" && n == 1 {
            filter_then_map(cx, tree, &m);
        }
        if m.of == "Iterator" && matches!(m.name, "map" | "flat_map") && n == 1 {
            kv_map(cx, tree, &m);
        }
        if matches!(m.name, "add" | "sub" | "offset" | "wrapping_add" | "wrapping_sub" | "wrapping_offset") && n == 1 {
            pointer(cx, tree, &m);
        }
    }
}

/// `|x| { let t = x; t }`.
pub(super) fn through_a_let(cx: &Cx, tree: &Tree, f: Id) -> bool {
    use ftl_types::tree::Stmt;
    let Some((pats, body)) = closure(cx, tree, f) else { return false };
    let [p] = pats[..] else { return false };
    let Some(l) = pat_local(tree, p) else { return false };
    let E::Block(ref stmts, Some(last)) = tree.exprs[body as usize].e else { return false };
    let [Stmt::Let(q, Some(v), None)] = stmts[..] else { return false };
    let is = |x: Id, l: u32| matches!(tree.exprs[x as usize].e, E::Local(n) if n == l);
    is(v, l) && pat_local(tree, q).is_some_and(|t| is(last, t))
}

/// Whether the type of a value is known without what is done with it: not where it starts from `None`, a macro
/// or a closure.
pub(super) fn certain(cx: &mut Cx, tree: &Tree, x: Id, depth: u32) -> bool {
    use ftl_types::tree::Stmt;
    let x = strip(tree, x);
    if depth > 8 || in_macro(cx, tree, x) || node_kind(cx, tree.spans[x as usize]) == K::MacroCall {
        return false;
    }
    match tree.exprs[x as usize].e {
        E::Local(l) => {
            let init = tree.exprs.iter().find_map(|e| match e.e {
                E::Block(ref stmts, _) => stmts.iter().find_map(|s| match *s {
                    Stmt::Let(p, Some(v), _) if pat_local(tree, p) == Some(l) => Some((p, v)),
                    _ => None,
                }),
                _ => None,
            });
            let Some((p, v)) = init else { return true };
            let (a, node) = tree.pat_spans[p as usize];
            let ast = cx.ast(a);
            let next = ast.nodes[node as usize].tok as usize + 1;
            if ast.tokens.kind.get(next) == Some(&b':') {
                let mut t = next + 1;
                while t < next + 40 && !matches!(ast.tokens.kind.get(t), Some(&b'=' | &b';') | None) {
                    if cx.text_or(a, t as u32) == "_" {
                        return false;
                    }
                    t += 1;
                }
                return true;
            }
            let v = peel_block(tree, v);
            let from_macro = node_kind(cx, tree.spans[v as usize]) == K::MacroCall || in_macro(cx, tree, v);
            let (va, vnode) = tree.spans[v as usize];
            let none = matches!(ctor(cx, tree, v), Some(("None", _))) && !crate::syntax::snippet(cx.low.c.r.s, va, vnode).contains("::<");
            !from_macro && !none && certain(cx, tree, v, depth + 1)
        }
        // `BTreeMap::new()`: what is in it comes from what is done with it later.
        E::Call(_, ref args) if args.is_empty() && !adt_args(cx, ty(tree, x)).is_empty() => {
            let (a, node) = tree.spans[x as usize];
            crate::syntax::snippet(cx.low.c.r.s, a, node).contains("::<")
        }
        E::Call(_, ref args) => args.iter().all(|&a| {
            let a = strip(tree, a);
            !matches!(tree.exprs[a as usize].e, E::Closure(_)) && certain(cx, tree, a, depth + 1)
        }),
        _ => true,
    }
}
