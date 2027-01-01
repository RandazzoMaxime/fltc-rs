//! `single_range_in_vec_init`, `unit_return_expecting_ord`, `redundant_async_block` and
//! `slow_vector_initialization`.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Future, Id, P, Stmt, Tree};
use ftl_types::ty::Kind;

use crate::{Cx, Group, Lint, MethodOf, NOWHERE, Pass, Rule, expr, help, lint};

static SINGLE_RANGE: Lint = lint("clippy::single_range_in_vec_init", Group::Suspicious);
static UNIT_ORD: Lint = lint("clippy::unit_return_expecting_ord", Group::Correctness);
static ASYNC: Lint = lint("clippy::redundant_async_block", Group::Complexity);
static SLOW: Lint = lint("clippy::slow_vector_initialization", Group::Perf);

pub static RULES: &[Rule] = &[Rule { lints: &[&SINGLE_RANGE, &UNIT_ORD, &ASYNC, &SLOW], pass: Pass::Body(uses) }];

/// The function of the standard library that `x` calls, and its arguments.
fn std_fn<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, x: Id) -> Option<(&'a str, Option<&'a str>, Vec<Id>)> {
    let E::Call(f, ref args) = tree.exprs[x as usize].e else { return None };
    let d = cx.called(tree, f)?;
    if !matches!(cx.crate_of(d), "core" | "alloc" | "std") {
        return None;
    }
    let of = match cx.method_of(d) {
        Some(MethodOf::Type(t)) => cx.adt(t).map(|a| a.0),
        Some(MethodOf::Trait(t, _)) => Some(t),
        None => None,
    };
    Some((cx.name(d), of, args.to_vec()))
}

fn uses(cx: &mut Cx, tree: &Tree) {
    for (k, x) in tree.exprs.iter().enumerate() {
        let k = k as Id;
        let at = tree.spans[k as usize];
        match x.e {
            E::Array(ref one) if one.len() == 1 => single_range(cx, tree, k, one[0]),
            E::Call(..) if !cx.from_macro(at.0) && expr::node(cx, tree, k) == K::Method => unit_ord(cx, tree, k),
            E::Closure(n) => redundant_async(cx, tree, k, n),
            E::Block(ref stmts, end) => slow(cx, tree, stmts, end),
            _ => {}
        }
    }
}

/// `[0..10]` and `vec![0..10]`.
fn single_range(cx: &mut Cx, tree: &Tree, array: Id, one: Id) {
    let (a, node) = tree.spans[one as usize];
    let kind = cx.ast(a).nodes[node as usize].kind;
    if !matches!(kind, K::Range | K::RangeInclusive) || cx.macro_written((a, node)) {
        return;
    }
    let mut at = tree.spans[array as usize];
    let vec = cx.from_macro(at.0);
    if vec {
        let Some(call) = help::from_call(cx, at.0, "vec") else { return };
        if cx.from_macro(call.0) {
            return;
        }
        at = call;
    } else if expr::node(cx, tree, array) != K::Array {
        return;
    }
    let n = cx.ast(a).nodes[node as usize];
    let ty = tree.exprs[one as usize].ty;
    let Kind::Adt(_, args) = cx.kind(ty) else { return };
    let element = cx.low.c.t.get(args).first().copied();
    // A range of both ends is only meant for each value if the values can be counted.
    if n.a != 0 && n.b != 0 && !element.is_some_and(|t| expr::is_integer(cx, t) || expr::prim_name(cx, t) == Some("char")) {
        return;
    }
    let Some((name, _)) = cx.adt(ty) else { return };
    let what = if vec { "a `Vec`" } else { "an array" };
    cx.emit(&SINGLE_RANGE, at, format!("{what} of `{name}` that is only one element"), vec![]);
}

/// A closure for a key that gives `()`, mostly by a `;` too many.
fn unit_ord(cx: &mut Cx, tree: &Tree, k: Id) {
    const METHODS: [&str; 6] = ["sort_by_key", "sort_unstable_by_key", "sort_by_cached_key", "max_by_key", "min_by_key", "binary_search_by_key"];
    let Some((name, _, args)) = std_fn(cx, tree, k) else { return };
    let Some(&last) = args.last() else { return };
    if !METHODS.contains(&name) {
        return;
    }
    let E::Closure(n) = tree.exprs[last as usize].e else { return };
    let c = &cx.low.c.closures[n as usize];
    let body = c.body;
    if matches!(cx.kind(c.ret), Kind::Tuple(l) if cx.low.c.t.get(l).is_empty()) && tree.exprs[body as usize].ty == c.ret {
        let text = "this closure returns the unit type which also implements Ord";
        cx.emit(&UNIT_ORD, tree.spans[last as usize], text, vec![]);
    }
}

/// `async { future.await }` for `future`.
fn redundant_async(cx: &mut Cx, tree: &Tree, k: Id, n: u32) {
    let at = tree.spans[k as usize];
    let c = &cx.low.c.closures[n as usize];
    if c.future != Future::Block || cx.from_macro(at.0) {
        return;
    }
    let body = help::peel_block(tree, c.body);
    let E::Await(awaited) = tree.exprs[body as usize].e else { return };
    let inner = tree.spans[body as usize];
    if cx.from_macro(inner.0) || expr::node(cx, tree, body) != K::Await {
        return;
    }
    let mut awaited = awaited;
    if let E::Call(f, ref args) = tree.exprs[awaited as usize].e
        && args.len() == 1
        && cx.called(tree, f).is_some_and(|d| cx.name(d) == "into_future")
    {
        awaited = args[0];
    }
    // What is awaited must be a future itself, and evaluating it must do nothing.
    let nothing = match tree.exprs[awaited as usize].e {
        E::Local(_) => true,
        E::Closure(m) => cx.low.c.closures[m as usize].future == Future::Block,
        _ => false,
    };
    if !nothing || cx.from_macro(tree.spans[awaited as usize].0) || !super::mutil_c::implements(cx, tree.exprs[awaited as usize].ty, &["core", "future", "Future"]) {
        return;
    }
    let reduced = help::snippet(cx, tree.spans[awaited as usize]);
    let notes = vec![(NOWHERE, format!("help: you can reduce it to: `{reduced}`"))];
    cx.emit(&ASYNC, at, "this async expression only awaits a single future", notes);
}

/// `let mut v = Vec::with_capacity(n); v.resize(n, 0);`
fn slow(cx: &mut Cx, tree: &Tree, stmts: &[Stmt], end: Option<Id>) {
    for (k, s) in stmts.iter().enumerate() {
        let (local, init) = match *s {
            Stmt::Let(p, Some(init), None) => match tree.pats[p as usize].p {
                P::Bind(l, ..) => (l, init),
                _ => continue,
            },
            _ => continue,
        };
        if cx.from_macro(tree.spans[init as usize].0) || !matches!(cx.adt(tree.exprs[init as usize].ty), Some(("Vec", "alloc"))) {
            continue;
        }
        let capacity = match std_fn(cx, tree, init) {
            Some(("new", _, args)) if args.is_empty() => None,
            Some(("with_capacity", _, args)) if args.len() == 1 => Some(args[0]),
            _ => continue,
        };
        // The first statement after it that names the vector.
        let rest = stmts[k + 1..].iter().filter_map(|s| match *s {
            Stmt::Expr(e) => Some(e),
            Stmt::Let(_, v, _) => v,
            _ => None,
        });
        let Some(next) = rest.chain(end).find(|&e| expr::uses(cx, tree, e, local)) else { continue };
        let Some((name, _, args)) = std_fn(cx, tree, next) else { continue };
        if args.is_empty() || expr::root_local(tree, args[0]) != Some(local) || cx.from_macro(tree.spans[next as usize].0) {
            continue;
        }
        let zero = |x: Id| help::int(tree, x) == Some(0);
        let len = match (name, args.len()) {
            ("resize", 3) if zero(args[2]) => Some(args[1]),
            ("extend", 2) => match std_fn(cx, tree, args[1]) {
                Some(("take", _, take)) if take.len() == 2 => match std_fn(cx, tree, take[0]) {
                    Some(("repeat", _, of)) if of.len() == 1 && zero(of[0]) => Some(take[1]),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        };
        let Some(len) = len else { continue };
        let of_capacity = matches!(std_fn(cx, tree, len), Some(("capacity", _, of)) if expr::root_local(tree, of[0]) == Some(local));
        let words = |x: Id| help::snippet(cx, tree.spans[x as usize]);
        if capacity.is_some_and(|c| !of_capacity && words(c) != words(len)) {
            continue;
        }
        let text = help::snippet(cx, tree.spans[len as usize]);
        let notes = vec![(NOWHERE, format!("help: consider replacing this with: `vec![0; {text}]`"))];
        cx.emit(&SLOW, tree.spans[init as usize], "slow zero-filling initialization", notes);
    }
}
