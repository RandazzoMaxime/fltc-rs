//! `mem_replace_*`, `option_map_unit_fn`, `result_map_unit_fn`, `from_str_radix_10`, `explicit_write` and
//! `borrow_deref_ref`: a call or borrow that has a shorter form.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Stmt, Tree};
use ftl_types::ty::{self, Kind};

use crate::help::{self, Std};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint, parents};

static TAKE: Lint = lint("clippy::mem_replace_option_with_none", Group::Style);
static REPLACE: Lint = lint("clippy::mem_replace_option_with_some", Group::Style);
static DEFAULT: Lint = lint("clippy::mem_replace_with_default", Group::Style);
static OPTION_UNIT: Lint = lint("clippy::option_map_unit_fn", Group::Complexity);
static RESULT_UNIT: Lint = lint("clippy::result_map_unit_fn", Group::Complexity);
static RADIX_10: Lint = lint("clippy::from_str_radix_10", Group::Style);
static EXPLICIT_WRITE: Lint = lint("clippy::explicit_write", Group::Complexity);
static BORROW_DEREF: Lint = lint("clippy::borrow_deref_ref", Group::Complexity);

pub static RULES: &[Rule] = &[Rule {
    lints: &[&TAKE, &REPLACE, &DEFAULT, &OPTION_UNIT, &RESULT_UNIT, &RADIX_10, &EXPLICIT_WRITE, &BORROW_DEREF],
    pass: Pass::Body(replacements),
}];

fn replacements(cx: &mut Cx, tree: &Tree) {
    let mut up = None;
    for k in 0..tree.exprs.len() as Id {
        match tree.exprs[k as usize].e {
            E::Call(..) => {
                let Some(at) = help::at(cx, tree, k) else { continue };
                let Some(call) = help::std_call(cx, tree, k) else { continue };
                let shape = help::node_kind(cx, tree, k);
                match (call.of, call.name) {
                    ("", "replace") if call.args.len() == 2 && cx.name(cx.parent(call.def)) == "mem" => {
                        mem_replace(cx, tree, k, at, &call, up.get_or_insert_with(|| parents(tree)))
                    }
                    ("Option" | "Result", "map") if shape == K::Method && call.args.len() == 2 => {
                        map_unit(cx, tree, k, at, &call, up.get_or_insert_with(|| parents(tree)))
                    }
                    (_, "from_str_radix") if shape == K::Call && call.args.len() == 2 => radix(cx, tree, at, &call),
                    ("Result", "unwrap") if shape == K::Method => explicit_write(cx, tree, at, &call),
                    _ => {}
                }
            }
            E::Ref(false, y) => borrow_deref(cx, tree, k, y, &mut up),
            _ => {}
        }
    }
}

/// `Default::default()` or what is the same.
fn is_default(cx: &mut Cx, tree: &Tree, x: Id) -> bool {
    match &tree.exprs[x as usize].e {
        E::Call(..) => help::std_call(cx, tree, x).is_some_and(|c| {
            c.args.is_empty()
                && (c.name == "default"
                    || c.name == "new" && matches!(c.of, "Vec" | "String" | "VecDeque" | "HashMap" | "HashSet" | "BTreeMap" | "BTreeSet" | "LinkedList" | "BinaryHeap"))
        }),
        E::Int(n) => n.get() == 0,
        E::Str(s) => s.is_empty(),
        E::Array(l) | E::Tuple(l) => l.iter().all(|&y| is_default(cx, tree, y)),
        _ => false,
    }
}

/// Whether the value of `x` is thrown away.
fn discarded(tree: &Tree, up: &[Id], x: Id) -> bool {
    let p = up[x as usize];
    p != Id::MAX && matches!(&tree.exprs[p as usize].e, E::Block(stmts, _) if stmts.iter().any(|s| matches!(s, Stmt::Expr(y) if *y == x)))
}

fn mem_replace(cx: &mut Cx, tree: &Tree, k: Id, at: (u32, u32), call: &Std, up: &[Id]) {
    let (mut dest, src) = (call.args[0], call.args[1]);
    while let E::Coerce(y) = tree.exprs[dest as usize].e {
        dest = y;
    }
    let is_some = |cx: &Cx, x: Id| match &tree.exprs[x as usize].e {
        E::Call(f, _) => cx.called(tree, *f).is_some_and(|d| cx.name(d) == "Some" && cx.crate_of(d) == "core"),
        E::Adt(d, ..) => cx.name(*d) == "Some" && cx.crate_of(*d) == "core",
        _ => false,
    };
    let none = match &tree.exprs[src as usize].e {
        E::Adt(d, ..) => cx.name(*d) == "None" && cx.crate_of(*d) == "core",
        _ => false,
    };
    if none {
        let notes = vec![(NOWHERE, "help: consider using `Option::take()` instead".into())];
        cx.emit(&TAKE, at, "replacing an `Option` with `None`", notes);
        return;
    }
    if is_some(cx, src) && help::msrv(cx, 1, 31) {
        let notes = vec![(NOWHERE, "help: consider using `Option::replace()` instead".into())];
        cx.emit(&REPLACE, at, "replacing an `Option` with `Some(..)`", notes);
        return;
    }
    let t = tree.exprs[src as usize].ty;
    let primitive = matches!(cx.kind(cx.peel(t)), Kind::Prim(_));
    if !discarded(tree, up, k) && !primitive && is_default(cx, tree, src) && !help::const_context(cx) && help::msrv(cx, 1, 40) {
        let notes = vec![(NOWHERE, "help: consider using `std::mem::take` instead".into())];
        cx.emit(&DEFAULT, at, "replacing a value of type `T` with `T::default()`", notes);
    }
}

fn map_unit(cx: &mut Cx, tree: &Tree, k: Id, at: (u32, u32), call: &Std, up: &[Id]) {
    if !discarded(tree, up, k) {
        return;
    }
    let unit = |cx: &Cx, t: ty::Ty| t == ty::UNIT || matches!(cx.kind(t), Kind::Never);
    let Kind::Adt(_, list) = cx.kind(tree.exprs[k as usize].ty) else { return };
    if !cx.low.c.t.get(list).first().copied().is_some_and(|u| unit(cx, u)) {
        return;
    }
    let what = match tree.exprs[call.args[1] as usize].e {
        E::Closure(n) if cx.low.c.closures[n as usize].pats.len() == 1 => "closure",
        E::Fn => "function",
        _ => return,
    };
    let (lint, a) = if call.of == "Option" { (&OPTION_UNIT, "an `Option`") } else { (&RESULT_UNIT, "a `Result`") };
    let text = format!("called `map(f)` on {a} value where `f` is a {what} that returns the unit type `()`");
    cx.emit(lint, at, text, vec![(NOWHERE, "help: use `if let` instead".into())]);
}

fn radix(cx: &mut Cx, tree: &Tree, at: (u32, u32), call: &Std) {
    let integer = matches!(call.of, "i8" | "i16" | "i32" | "i64" | "i128" | "isize" | "u8" | "u16" | "u32" | "u64" | "u128" | "usize");
    let ten = help::int(tree, call.args[1]) == Some(10) && help::node_kind(cx, tree, call.args[1]) == K::Literal;
    if (integer || call.of == "NonZero" && help::msrv(cx, 1, 98)) && ten && !help::const_context(cx) {
        let text = "this call to `from_str_radix` can be replaced with a call to `str::parse`";
        cx.emit(&RADIX_10, at, text, vec![(NOWHERE, "help: try `str::parse`".into())]);
    }
}

fn explicit_write(cx: &mut Cx, tree: &Tree, at: (u32, u32), unwrap: &Std) {
    let inner = help::peel_block(tree, unwrap.args[0]);
    // `write!` binds its arguments first.
    let inner = match &tree.exprs[inner as usize].e {
        E::Block(stmts, Some(end)) => match (&stmts[..], &tree.exprs[*end as usize].e) {
            ([Stmt::Let(_, Some(value), _)], E::Local(_)) => *value,
            _ => inner,
        },
        _ => inner,
    };
    let Some(write) = help::std_call(cx, tree, inner) else { return };
    if write.name != "write_fmt" || write.args.len() != 2 {
        return;
    }
    let Some(stream) = help::std_call(cx, tree, help::peel_refs(tree, write.args[0])) else { return };
    let (stream_name, prefix) = match stream.name {
        "stdout" if stream.args.is_empty() => ("stdout", ""),
        "stderr" if stream.args.is_empty() => ("stderr", "e"),
        _ => return,
    };
    if cx.in_test() {
        return;
    }
    let call = help::macro_call(cx, tree.spans[inner as usize].0).map(|c| help::call_text(cx, c));
    let (used, instead) = match call {
        Some(c) if c.starts_with("writeln!") => (format!("writeln!({stream_name}(), ...)"), "println"),
        Some(c) if c.starts_with("write!") => (format!("write!({stream_name}(), ...)"), "print"),
        _ => (format!("{stream_name}().write_fmt(...)"), "print"),
    };
    let notes = vec![(NOWHERE, format!("help: try `{prefix}{instead}!`"))];
    cx.emit(&EXPLICIT_WRITE, at, format!("use of `{used}.unwrap()`"), notes);
}

fn borrow_deref(cx: &mut Cx, tree: &Tree, k: Id, y: Id, up: &mut Option<Vec<Id>>) {
    let E::Deref(target) = tree.exprs[y as usize].e else { return };
    let Some(at) = help::at(cx, tree, k) else { return };
    if help::node_kind(cx, tree, k) != K::Ref || help::node_kind(cx, tree, y) != K::Deref || tree.spans[k as usize] == tree.spans[y as usize] {
        return;
    }
    if help::at(cx, tree, target).is_none() || help::node_kind(cx, tree, target) == K::Deref {
        return;
    }
    if !matches!(cx.kind(tree.exprs[target as usize].ty), Kind::Ref(false, _)) {
        return;
    }
    let up = up.get_or_insert_with(|| parents(tree));
    let mut p = up[k as usize];
    // What it is turned into, and what borrows it again.
    while p != Id::MAX {
        let added = tree.spans[p as usize] == tree.spans[k as usize];
        match tree.exprs[p as usize].e {
            E::Ref(true, _) => return,
            E::Coerce(_) | E::Deref(_) | E::OverDeref(_) | E::Ref(false, _) if added => {}
            E::Deref(_) => return,
            _ => break,
        }
        if matches!(cx.kind(tree.exprs[p as usize].ty), Kind::Ref(true, _)) {
            return;
        }
        p = up[p as usize];
    }
    // A `let mut` of it may be borrowed or written.
    let mutable = tree.exprs.iter().any(|x| {
        matches!(&x.e, E::Block(stmts, _) if stmts.iter().any(|s| matches!(s, Stmt::Let(pat, Some(v), _) if *v == k && tree.pats[*pat as usize].ty == tree.exprs[k as usize].ty
            && help::binding(tree, *pat).is_some_and(|l| tree.exprs.iter().any(|x| matches!(x.e, E::Ref(true, z) | E::Assign(z, _) if matches!(tree.exprs[z as usize].e, E::Local(m) if m == l)))))))
    });
    // In a closure, borrowing again may be what keeps the borrow short.
    let in_closure = cx.low.c.closures.iter().any(|c| c.tree == tree.number && help::any(cx, tree, c.body, &mut |x| x == k));
    if mutable || in_closure {
        return;
    }
    let notes = vec![(NOWHERE, "help: if you would like to reborrow, try removing `&*`".into())];
    cx.emit(&BORROW_DEREF, at, "deref on an immutable reference", notes);
}
