//! Calls of methods of the library that do nothing, or not what they seem to.

use ftl_types::tree::{E, Id, Stmt, Tree};
use ftl_types::ty::{Kind, UNIT};

use crate::rules::mutil::*;
use crate::{Cx, Group, Lint, Pass, Rule, lint, parents};
use crate::rules::m_misc_b::*;

pub(super) static SKIP_ZERO: Lint = lint("clippy::iter_skip_zero", Group::Correctness);

pub(super) static STEP_ZERO: Lint = lint("clippy::iterator_step_by_zero", Group::Correctness);

pub(super) static RESIZE_ZERO: Lint = lint("clippy::vec_resize_to_zero", Group::Correctness);

pub(super) static UNIT_HASH: Lint = lint("clippy::unit_hash", Group::Correctness);

pub(super) static UNINIT: Lint = lint("clippy::uninit_assumed_init", Group::Correctness);

pub(super) static SEEK_CURRENT: Lint = lint("clippy::seek_from_current", Group::Complexity);

pub(super) static SEEK_REWIND: Lint = lint("clippy::seek_to_start_instead_of_rewind", Group::Complexity);

pub(super) static SUSPICIOUS_MAP: Lint = lint("clippy::suspicious_map", Group::Suspicious);

pub(super) static EXTEND_DRAIN: Lint = lint("clippy::extend_with_drain", Group::Perf);

pub(super) static DRAIN_COLLECT: Lint = lint("clippy::drain_collect", Group::Perf);

pub(super) static COMMAND_ARG: Lint = lint("clippy::suspicious_command_arg_space", Group::Suspicious);

pub(super) static TO_OWNED: Lint = lint("clippy::suspicious_to_owned", Group::Suspicious);

pub(super) static WAKER: Lint = lint("clippy::waker_clone_wake", Group::Perf);

pub(super) static MUTEX: Lint = lint("clippy::mut_mutex_lock", Group::Style);

pub(super) static PUSH_ROOT: Lint = lint("clippy::path_buf_push_overwrite", Group::Nursery);

pub(super) static MIN_MAX: Lint = lint("clippy::unnecessary_min_or_max", Group::Complexity);

pub(super) static AS_SLICE: Lint = lint("clippy::unnecessary_as_slice", Group::Complexity);

pub(super) static ZIP_RANGE: Lint = lint("clippy::range_zip_with_len", Group::Complexity);

pub static RULES: &[Rule] = &[Rule {
    lints: &[
        &SKIP_ZERO, &STEP_ZERO, &RESIZE_ZERO, &UNIT_HASH, &UNINIT, &SEEK_CURRENT, &SEEK_REWIND, &SUSPICIOUS_MAP, &EXTEND_DRAIN, &DRAIN_COLLECT,
        &COMMAND_ARG, &TO_OWNED, &WAKER, &MUTEX, &PUSH_ROOT, &MIN_MAX, &AS_SLICE, &ZIP_RANGE,
    ],
    pass: Pass::Body(misc),
}];

/// An integer that is written, or that a `const` of the workspace is written as.
pub(super) fn number(cx: &Cx, tree: &Tree, x: Id) -> Option<u128> {
    if let Some(n) = lit_int(tree, x) {
        return Some(n);
    }
    let E::Const(d, _) = tree.exprs[x as usize].e else { return None };
    let def = cx.def(d);
    let ast = cx.ast(def.ast);
    let n = ast.nodes[def.node as usize];
    if n.kind != ftl_syntax::Kind::Const {
        return None;
    }
    let text = crate::syntax::snippet(cx.low.c.r.s, def.ast, def.node);
    text.split_once('=')?.1.trim().trim_end_matches(';').replace('_', "").parse().ok()
}

pub(super) fn misc(cx: &mut Cx, tree: &Tree) {
    let mut up = None;
    for k in 0..tree.exprs.len() as Id {
        let Some(m) = mcall(cx, tree, k) else { continue };
        if !m.std {
            continue;
        }
        match (m.of, m.name, m.args.len()) {
            ("Iterator", "skip", 1) if number(cx, tree, m.args[0]) == Some(0) => {
                let at = tree.spans[m.args[0] as usize];
                cx.emit(&SKIP_ZERO, at, "usage of `.skip(0)`", vec![(crate::NOWHERE, "note: this call to `skip` does nothing and is useless; remove it".into())]);
            }
            ("Iterator", "step_by", 1) if number(cx, tree, m.args[0]) == Some(0) => {
                cx.emit(&STEP_ZERO, m.at, "`Iterator::step_by(0)` will panic at runtime", vec![]);
            }
            ("Vec", "resize", 2) if lit_int(tree, m.args[0]) == Some(0) && lit_int(tree, m.args[1]).is_some() => {
                let help = (crate::NOWHERE, "help: ...or you can empty the vector with: `clear()`".into());
                cx.emit(&RESIZE_ZERO, m.at, "emptying a vector with `resize`", vec![(crate::NOWHERE, "help: the arguments may be inverted...".into()), help]);
            }
            ("Hash", "hash", 1) if ty(tree, m.recv) == UNIT => {
                cx.emit(&UNIT_HASH, m.at, "this call to `hash` on the unit type will do nothing", vec![]);
            }
            ("MaybeUninit", "assume_init", 0) => uninit(cx, tree, &m),
            ("Seek", "seek", 1) => seek(cx, tree, &m, &mut up),
            ("Iterator", "count", 0) => suspicious_map(cx, tree, &m),
            ("Extend", "extend", 1) => extend_drain(cx, tree, &m),
            ("Iterator", "collect", 0) => drain_collect(cx, tree, &m),
            ("Command", "arg", 1) if std_adt(cx, cx.peel(ty(tree, m.recv))) == "Command" || peeled(cx, ty(tree, m.recv)) == "Command" => {
                let arg = m.args[0];
                if let Some((a, _)) = lit_str(tree, arg).and_then(|s| std::str::from_utf8(s).ok()).and_then(|s| s.split_once(' '))
                    && a.starts_with('-')
                    && a.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
                {
                    cx.emit(&COMMAND_ARG, tree.spans[arg as usize], "single argument that looks like it should be multiple arguments", vec![]);
                }
            }
            ("ToOwned", "to_owned", 0) if std_adt(cx, ty(tree, m.k)) == "Cow" => {
                let msg = format!("this `to_owned` call clones the `{}` itself and does not cause its contents to become owned", cx.low.c.show(ty(tree, m.k)));
                cx.emit(&TO_OWNED, m.at, msg, vec![]);
            }
            ("Waker", "wake", 0) => {
                if let Some(c) = inner(cx, tree, &m)
                    && c.is("Clone", "clone")
                {
                    cx.emit(&WAKER, m.at, "cloning a `Waker` only to wake it", vec![(crate::NOWHERE, "help: replace with `wake_by_ref()`".into())]);
                }
            }
            ("Mutex", "lock", 0) => {
                // Only through mutable references, straight to the lock.
                let mut t = ty(tree, m.recv);
                let mut refs = 0;
                while let Kind::Ref(true, u) = cx.kind(t) {
                    (t, refs) = (u, refs + 1);
                }
                if refs > 0 && std_adt(cx, t) == "Mutex" {
                    let msg = "calling `&mut Mutex::lock` unnecessarily locks an exclusive (mutable) reference";
                    cx.emit(&MUTEX, m.name_at, msg, vec![(crate::NOWHERE, "help: change this to `get_mut`".into())]);
                }
            }
            ("PathBuf", "push", 1) => {
                let arg = m.args[0];
                if lit_str(tree, arg).is_some_and(|s| s.first() == Some(&b'/')) {
                    let msg = "calling `push` with '/' or '\\' (file system root) will overwrite the previous path definition";
                    cx.emit(&PUSH_ROOT, tree.spans[arg as usize], msg, vec![]);
                }
            }
            ("Vec", "as_slice" | "as_mut_slice", 0) => as_slice(cx, tree, &m, &mut up),
            ("Iterator", "zip", 1) => zip_range(cx, tree, &m),
            ("Ord", "min" | "max", 1) => min_max(cx, tree, &m),
            _ => {}
        }
    }
}

pub(super) fn uninit<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let Some((d, args)) = path_call(cx, tree, m.recv) else { return };
    if !args.is_empty() || std_name(cx, d) != "uninit" {
        return;
    }
    let t = ty(tree, m.k);
    // Arrays and tuples of `MaybeUninit` and of `()` are fine without a value.
    fn fine(cx: &Cx, t: ftl_types::ty::Ty) -> bool {
        match cx.kind(t) {
            Kind::Array(u, n) => matches!(cx.kind(n), Kind::Const(0)) || fine(cx, u),
            Kind::Tuple(l) => cx.low.c.t.get(l).iter().all(|&u| fine(cx, u)),
            _ => std_adt(cx, t) == "MaybeUninit",
        }
    }
    // A struct of such fields is fine too.
    let only = match cx.kind(t) {
        Kind::Adt(d, _) if std_adt(cx, t).is_empty() && cx.def(d).kind == ftl_syntax::Kind::Struct => {
            let fields = cx.low.c.fields(d);
            fields.iter().all(|f| fine(cx, f.ty))
        }
        Kind::Adt(d, _) if std_adt(cx, t).is_empty() && cx.def(d).kind == ftl_syntax::Kind::Union => true,
        _ => false,
    };
    if !fine(cx, t) && !only {
        cx.emit(&UNINIT, m.at, "this call for this type may be undefined behavior", vec![]);
    }
}

pub(super) fn seek<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>, up: &mut Option<Vec<Id>>) {
    let arg = m.args[0];
    let Some((variant, fields)) = ctor(cx, tree, arg) else { return };
    if fields.len() != 1 || lit_int(tree, fields[0]) != Some(0) {
        return;
    }
    if variant == "Current" && msrv(cx, 1, 51) {
        cx.emit(&SEEK_CURRENT, m.at, "using `SeekFrom::Current` to start from current position", vec![(crate::NOWHERE, "help: replace with `stream_position()`".into())]);
    }
    if variant == "Start" && msrv(cx, 1, 55) {
        // `rewind` gives `()`, so not where the position is used.
        let up = up.get_or_insert_with(|| parents(tree));
        let mut x = m.k;
        if up[x as usize] != Id::MAX && matches!(tree.exprs[up[x as usize] as usize].e, E::Try(..)) {
            x = up[x as usize];
        }
        let p = up[x as usize];
        let discarded = p != Id::MAX && matches!(tree.exprs[p as usize].e, E::Block(ref s, _) if s.iter().any(|s| matches!(s, Stmt::Expr(y) if *y == x)));
        if discarded {
            cx.emit(&SEEK_REWIND, m.name_at, "used `seek` to go to the start of the stream", vec![(crate::NOWHERE, "help: replace with `rewind()`".into())]);
        }
    }
}

pub(super) fn suspicious_map<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let Some(f) = inner(cx, tree, m) else { return };
    if !f.is("Iterator", "map") || f.args.len() != 1 {
        return;
    }
    let init = or_init(cx, tree, f.args[0]);
    let E::Closure(n) = tree.exprs[strip(tree, init) as usize].e else { return };
    let body = cx.low.c.closures[n as usize].body;
    if ty(tree, body) == UNIT {
        return;
    }
    // Not one that changes something.
    let mut changes = false;
    each(cx, tree, body, &mut |y| {
        changes |= matches!(tree.exprs[y as usize].e, E::Assign(..) | E::AssignOp(..) | E::Ref(true, _));
    });
    if !changes {
        let help = "help: make sure you did not confuse `map` with `filter`, `for_each` or `inspect`".to_string();
        cx.emit(&SUSPICIOUS_MAP, m.at, "this call to `map()` won't have an effect on the call to `count()`", vec![(crate::NOWHERE, help)]);
    }
}

/// Whether the arguments of `drain` take all: none, `..`, `0..` or `..len`.
pub(super) fn drains_all(cx: &mut Cx, tree: &Tree, from: Id, args: &[Id]) -> bool {
    let &[range] = args else { return args.is_empty() };
    let E::Adt(d, ref fields, _) = tree.exprs[range as usize].e else { return false };
    let is_len = |cx: &mut Cx, x: Id| mcall(cx, tree, x).is_some_and(|l| l.name == "len" && l.args.is_empty() && same(cx, tree, l.recv, from));
    match (std_name(cx, d), &fields[..]) {
        ("RangeFull", _) => true,
        ("RangeFrom", &[(_, a)]) => lit_int(tree, a) == Some(0),
        ("RangeTo", &[(_, b)]) => is_len(cx, b),
        ("Range", &[(_, a), (_, b)]) => lit_int(tree, a) == Some(0) && is_len(cx, b),
        _ => false,
    }
}
