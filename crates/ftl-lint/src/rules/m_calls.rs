//! What is given to calls: temporaries, copies that a borrow would do for, literals that have a name.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};

use crate::rules::mutil::*;
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};
use crate::rules::m_calls_b::*;

pub(super) static SWAP: Lint = lint("clippy::swap_with_temporary", Group::Complexity);

pub(super) static FILTER_MAP: Lint = lint("clippy::unnecessary_filter_map", Group::Complexity);

pub(super) static FIND_MAP: Lint = lint("clippy::unnecessary_find_map", Group::Complexity);

pub(super) static READ_LINE: Lint = lint("clippy::read_line_without_trim", Group::Correctness);

pub(super) static ONE_ITEM: Lint = lint("clippy::iter_on_single_items", Group::Nursery);

pub(super) static NO_ITEM: Lint = lint("clippy::iter_on_empty_collections", Group::Nursery);

pub(super) static IP: Lint = lint("clippy::ip_constant", Group::Pedantic);

pub(super) static TRY_FOLD: Lint = lint("clippy::manual_try_fold", Group::Perf);

pub(super) static REPLACE: Lint = lint("clippy::collapsible_str_replace", Group::Perf);

pub(super) static C_STR: Lint = lint("clippy::manual_c_str_literals", Group::Complexity);

pub static RULES: &[Rule] = &[Rule {
    lints: &[&SWAP, &FILTER_MAP, &FIND_MAP, &READ_LINE, &ONE_ITEM, &NO_ITEM, &IP, &TRY_FOLD, &REPLACE, &C_STR],
    pass: Pass::Body(calls),
}];

pub(super) fn help(text: &str) -> Vec<((u32, u32), String)> {
    vec![(NOWHERE, format!("help: {text}"))]
}

pub(super) fn calls(cx: &mut Cx, tree: &Tree) {
    for k in 0..tree.exprs.len() as Id {
        function(cx, tree, k);
        let Some(m) = mcall(cx, tree, k) else { continue };
        if !m.std {
            continue;
        }
        match (m.of, m.name, m.args.len()) {
            ("Iterator", "filter_map" | "find_map", 1) => mapping(cx, tree, &m),
            ("Stdin", "read_line", 1) => read_line(cx, tree, &m),
            ("slice" | "Option", "iter" | "iter_mut", 0) | ("IntoIterator", "into_iter", 0) => few(cx, tree, &m),
            ("Iterator", "fold", 2) => try_fold(cx, tree, &m),
            ("str", "replace", 2) => replaces(cx, tree, &m),
            ("str" | "slice", "as_ptr", 0) => c_str(cx, tree, &m),
            _ => {}
        }
    }
}

/// `std::mem::swap` with a temporary, `Ipv4Addr::new(127, 0, 0, 1)`.
pub(super) fn function(cx: &mut Cx, tree: &Tree, k: Id) {
    let Some((d, args)) = path_call(cx, tree, k) else { return };
    let at = tree.spans[k as usize];
    if macro_written(cx, at) || node_kind(cx, at) != K::Call {
        return;
    }
    let name = std_name(cx, d);
    if name == "swap" && args.len() == 2 && cx.name(cx.parent(d)) == "mem" {
        let temporary = |cx: &mut Cx, x: Id| {
            let E::Ref(true, y) = tree.exprs[x as usize].e else { return false };
            path_call(cx, tree, y).is_some() || matches!(tree.exprs[y as usize].e, E::Int(_) | E::Str(_) | E::Array(_) | E::Adt(..))
        };
        let (a, b) = (temporary(cx, args[0]), temporary(cx, args[1]));
        if a && b {
            cx.emit(&SWAP, at, "swapping temporary values has no effect", vec![]);
        } else if a || b {
            cx.emit(&SWAP, at, "swapping with a temporary value is inefficient", help("use assignment instead"));
        }
    }
    if name == "new" && matches!(args.len(), 4 | 8) && matches!(peeled(cx, ty(tree, k)), "Ipv4Addr" | "Ipv6Addr") {
        let values: Option<Vec<u128>> = args.iter().map(|&a| lit_int(tree, a)).collect();
        let constant = match values.as_deref() {
            Some([0, 0, 0, 0] | [0, 0, 0, 0, 0, 0, 0, 0]) => "UNSPECIFIED",
            Some([127, 0, 0, 1] | [0, 0, 0, 0, 0, 0, 0, 1]) => "LOCALHOST",
            Some([255, 255, 255, 255]) => "BROADCAST",
            _ => return,
        };
        cx.emit(&IP, at, "hand-coded well-known IP address", help(&format!("use `{constant}`")));
    }
}

/// Whether each way out of the closure is `None` or `Some` of the argument itself.
pub(super) struct Gives {
    pub(super) maps: bool,
    pub(super) filters: bool,
}

pub(super) fn gives(cx: &mut Cx, tree: &Tree, x: Id, arg: u32, out: &mut Gives) {
    let is = |x: Id| matches!(tree.exprs[x as usize].e, E::Local(n) if n == arg);
    match ctor(cx, tree, x) {
        Some(("None", _)) => return out.filters = true,
        Some(("Some", args)) => {
            if !args.first().is_some_and(|&a| is(a)) {
                out.maps = true;
            }
            return;
        }
        _ => {}
    }
    match tree.exprs[x as usize].e {
        E::Block(_, Some(last)) => gives(cx, tree, last, arg, out),
        E::If(_, a, Some(b)) => {
            gives(cx, tree, a, arg, out);
            gives(cx, tree, b, arg, out);
        }
        E::Match(_, ref arms) => {
            for arm in arms {
                gives(cx, tree, arm.2, arg, out);
            }
        }
        _ => {
            if let Some(c) = mcall_any(cx, tree, x)
                && c.std
                && c.of == "bool"
                && matches!(c.name, "then" | "then_some")
                && let [then] = c.args[..]
            {
                out.filters = true;
                let value = closure(cx, tree, then).map_or(then, |(_, b)| peel_block(tree, b));
                if !is(value) {
                    out.maps = true;
                }
            } else if !matches!(tree.exprs[x as usize].e, E::Never(_)) {
                out.maps = true;
                out.filters = true;
            }
        }
    }
}

pub(super) fn mapping<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let Some((pats, body)) = closure(cx, tree, m.args[0]) else { return };
    let [p] = pats[..] else { return };
    let Some(l) = pat_local(tree, p) else { return };
    let mut out = Gives { maps: false, filters: false };
    gives(cx, tree, body, l, &mut out);
    let mut returns = vec![];
    let mut tries = false;
    each_own(cx, tree, body, &mut |x| {
        // `?` is a way out with `None`.
        tries |= matches!(tree.exprs[x as usize].e, E::Try(..));
        if let E::Return(Some(y)) = tree.exprs[x as usize].e {
            returns.push(y);
        }
    });
    if tries {
        return;
    }
    for y in returns {
        gives(cx, tree, y, l, &mut out);
    }
    let find = m.name == "find_map";
    let item = tree.pats[p as usize].ty;
    let sugg = if !out.filters {
        // `filter_map(|x| Some(y))` of a path only.
        if !find && ctor(cx, tree, body).is_some_and(|(n, a)| n == "Some" && a.first().is_some_and(|&v| matches!(tree.exprs[v as usize].e, E::Local(_)))) {
            cx.emit(&FILTER_MAP, m.name_at, "this call to `.filter_map(..)` is unnecessary", vec![]);
            return;
        }
        if find { "map(..).next()" } else { "map(..)" }
    } else if !out.maps && is_copy(cx, item) && adt_args(cx, ty(tree, body)).first() == Some(&item) {
        if find { "find(..)" } else { "filter(..)" }
    } else {
        return;
    };
    let lint = if find { &FIND_MAP } else { &FILTER_MAP };
    cx.emit(lint, m.name_at, format!("this `.{}(..)` can be written more simply using `.{sugg}`", m.name), vec![]);
}
