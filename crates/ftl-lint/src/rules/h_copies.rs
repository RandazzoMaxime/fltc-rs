//! Copies that are not needed: element by element where a slice copies, owned values that are only borrowed, and a
//! `map` that gives back what it got.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, P, Stmt, Tree};
use ftl_types::ty::Kind;

use crate::rules::mutil::*;
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, expr, lint, parents};

static MEMCPY: Lint = lint("clippy::manual_memcpy", Group::Perf);
static TO_OWNED: Lint = lint("clippy::unnecessary_to_owned", Group::Perf);
static INSPECT: Lint = lint("clippy::manual_inspect", Group::Complexity);

pub static RULES: &[Rule] = &[Rule { lints: &[&MEMCPY, &TO_OWNED, &INSPECT], pass: Pass::Body(copies) }];

fn copies(cx: &mut Cx, tree: &Tree) {
    let mut up = None;
    for k in 0..tree.exprs.len() as Id {
        match tree.exprs[k as usize].e {
            E::For(_, pat, it, _, body) if !macro_written(cx, tree.spans[k as usize]) => memcpy(cx, tree, k, pat, it, body),
            E::Ref(false, y) => to_owned(cx, tree, k, y, &mut up),
            E::Call(..) => inspect(cx, tree, k),
            _ => {}
        }
    }
}

/// `i`, `i + n`, `i - n` or `n + i` with an `n` that does not change with `i`.
fn offset(cx: &mut Cx, tree: &Tree, x: Id, i: u32) -> bool {
    if local(tree, x) == Some(i) {
        return true;
    }
    match expr::binary(cx, tree, x) {
        // The other side is a number or a name.
        Some((K::Add, a, b)) => local(tree, a) == Some(i) && plain(tree, b, i) || local(tree, b) == Some(i) && plain(tree, a, i),
        Some((K::Sub, a, b)) => local(tree, a) == Some(i) && plain(tree, b, i),
        _ => false,
    }
}

fn plain(tree: &Tree, x: Id, i: u32) -> bool {
    match tree.exprs[strip(tree, x) as usize].e {
        E::Int(_) | E::Const(..) | E::Param(_) => true,
        E::Local(l) => l != i,
        _ => false,
    }
}

/// `base[i]` of a slice, an array or a vector: the base.
fn element(cx: &mut Cx, tree: &Tree, x: Id, i: u32) -> Option<Id> {
    let (base, index) = match tree.exprs[x as usize].e {
        E::Index(a, b) | E::OverIndex(a, b) => (a, b),
        E::Deref(y) | E::OverDeref(y) => match tree.exprs[y as usize].e {
            E::Call(_, ref args) if args.len() == 2 => (args[0], args[1]),
            _ => return None,
        },
        _ => return None,
    };
    let base = strip(tree, base);
    let t = cx.peel(ty(tree, base));
    let slices = matches!(cx.kind(t), Kind::Slice(_) | Kind::Array(..)) || std_adt(cx, t) == "Vec";
    (slices && !uses_local(cx, tree, base, i) && offset(cx, tree, index, i)).then_some(base)
}

fn memcpy(cx: &mut Cx, tree: &Tree, k: Id, pat: u32, it: Id, body: Id) {
    let P::Bind(i, ftl_types::tree::By::Value, None) = tree.pats[pat as usize].p else { return };
    let range = strip(tree, expr::for_over(cx, tree, it));
    let t = ty(tree, range);
    if !matches!(std_adt(cx, t), "Range" | "RangeInclusive") || expr::in_const(cx) {
        return;
    }
    let E::Block(ref stmts, end) = tree.exprs[body as usize].e else { return };
    let mut all: Vec<Id> = vec![];
    for s in stmts {
        let Stmt::Expr(x) = *s else { return };
        all.push(x);
    }
    all.extend(end);
    if all.is_empty() {
        return;
    }
    let mut targets = vec![];
    let mut sources = vec![];
    for x in all {
        let E::Assign(to, from) = tree.exprs[peel_block(tree, x) as usize].e else { return };
        let from = match mcall(cx, tree, from) {
            Some(m) if m.name == "clone" && m.args.is_empty() => m.recv,
            _ => from,
        };
        let (Some(a), Some(b)) = (element(cx, tree, to, i), element(cx, tree, from, i)) else { return };
        if !is_copy(cx, ty(tree, to)) {
            return;
        }
        targets.push(text(cx, tree, a));
        sources.push(text(cx, tree, b));
    }
    // A copy within one slice is another operation.
    if sources.iter().any(|s| targets.contains(s)) {
        return;
    }
    cx.emit(&MEMCPY, tree.spans[k as usize], "it looks like you're manually copying between slices", vec![(NOWHERE, "help: try replacing the loop by `copy_from_slice`".into())]);
}

/// `&x.to_string()` where `&x` gives the same by `Deref`.
fn to_owned(cx: &mut Cx, tree: &Tree, k: Id, call: Id, up: &mut Option<Vec<Id>>) {
    let at = tree.spans[k as usize];
    // A `&` that is written.
    if at == tree.spans[call as usize] || macro_written(cx, at) {
        return;
    }
    let Some(m) = mcall(cx, tree, call) else { return };
    if !m.std || !m.args.is_empty() || !matches!(m.name, "to_string" | "to_owned" | "to_vec" | "to_path_buf" | "to_os_string") {
        return;
    }
    let up = up.get_or_insert_with(|| parents(tree));
    // What is done to the `&` without being written ends in what is asked for.
    let mut top = k;
    while up[top as usize] != Id::MAX && tree.spans[up[top as usize] as usize] == at {
        top = up[top as usize];
    }
    let wanted = cx.peel(ty(tree, top));
    let owned = ty(tree, call);
    let source = cx.peel(ty(tree, m.recv));
    // The owned value was only lent as what it derefs to, which the source gives too.
    let gives = source == wanted
        || matches!(
            (std_adt(cx, source), cx.low.c.show(wanted).as_str()),
            ("String", "str") | ("PathBuf", "std::path::Path" | "Path") | ("OsString", "std::ffi::OsStr" | "OsStr") | ("CString", "std::ffi::CStr" | "CStr")
        )
        || std_adt(cx, source) == "Vec" && matches!(cx.kind(wanted), Kind::Slice(_));
    // clippy is silent on some `String`s shown again; only `str` is sure.
    if wanted == owned || !gives || m.name == "to_string" && cx.low.c.show(source) != "str" {
        return;
    }
    // Where the same value is also borrowed to change, the copy is what makes that possible.
    let Some(root) = expr::root_local(tree, m.recv) else { return };
    let mut outer = top;
    while up[outer as usize] != Id::MAX && !matches!(tree.exprs[outer as usize].e, E::Call(..)) {
        outer = up[outer as usize];
    }
    let mut changed = false;
    each(cx, tree, outer, &mut |y| {
        changed |= matches!(tree.exprs[y as usize].e, E::Ref(true, z) if expr::root_local(tree, z) == Some(root))
    });
    if changed {
        return;
    }
    let help = format!("help: use `&{}`", text(cx, tree, m.recv));
    cx.emit(&TO_OWNED, at, format!("unnecessary use of `{}`", m.name), vec![(NOWHERE, help)]);
}

/// `.map(|x| { f(&x); x })`.
fn inspect(cx: &mut Cx, tree: &Tree, k: Id) {
    let Some(m) = mcall(cx, tree, k) else { return };
    let instead = match (m.of, m.name) {
        ("Iterator", "map") => "inspect",
        ("Option" | "Result", "map") if cx.msrv_is(1, 76) => "inspect",
        ("Result", "map_err") if cx.msrv_is(1, 76) => "inspect_err",
        _ => return,
    };
    if !m.std || m.args.len() != 1 {
        return;
    }
    let E::Closure(n) = tree.exprs[strip(tree, m.args[0]) as usize].e else { return };
    let c = &cx.low.c.closures[n as usize];
    let (pats, body) = (c.pats.clone(), c.body);
    let [p] = pats[..] else { return };
    let Some(l) = pat_local(tree, p) else { return };
    let E::Block(ref stmts, Some(end)) = tree.exprs[body as usize].e else { return };
    if stmts.is_empty() || !matches!(tree.exprs[end as usize].e, E::Local(x) if x == l) {
        return;
    }
    let copy = is_copy(cx, tree.pats[p as usize].ty);
    let mut uses = vec![];
    let mut borrowed = vec![];
    let mut ok = true;
    for s in stmts {
        let roots: Vec<Id> = match *s {
            Stmt::Let(_, v, other) => v.into_iter().chain(other).collect(),
            Stmt::Super(_, v) => v.into_iter().collect(),
            Stmt::Expr(x) => vec![x],
        };
        for x in roots {
            // An operator would not take the reference for what it compares.
            each(cx, tree, x, &mut |y| {
                if matches!(node_kind(cx, tree.spans[y as usize]), K::Eq | K::Ne | K::Lt | K::Le | K::Gt | K::Ge) {
                    each(cx, tree, y, &mut |z| ok &= copy || !matches!(tree.exprs[z as usize].e, E::Local(w) if w == l));
                }
            });
            each(cx, tree, x, &mut |y| match tree.exprs[y as usize].e {
                E::Local(z) if z == l => uses.push(y),
                E::Ref(false, z) => borrowed.push(z),
                E::Ref(true, z) | E::Assign(z, _) | E::AssignOp(_, z, _) => ok &= expr::root_local(tree, z) != Some(l),
                E::Return(_) | E::Try(..) => ok = false,
                _ => {}
            });
        }
    }
    // Without `Copy`, what is passed on may only have been lent.
    if !ok || !copy && !uses.iter().all(|u| borrowed.contains(u)) {
        return;
    }
    let msg = format!("using `{}` over `{instead}`", m.name);
    cx.emit(&INSPECT, m.name_at, msg, vec![(NOWHERE, "help: try".into())]);
}
