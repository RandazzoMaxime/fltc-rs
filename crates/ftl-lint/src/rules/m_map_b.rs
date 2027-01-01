//! More of `m_map`.


use ftl_types::tree::{E, Id, Tree};

use crate::rules::mutil::*;
use crate::Cx;
use crate::rules::m_map::*;

/// `and_then(|x| Some(y))`, which `map` says.
pub(super) fn bind<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let (variant, bad, good) = match (m.of, m.name) {
        ("Option", "and_then") => ("Some", "and_then", "map"),
        ("Result", "and_then") => ("Ok", "and_then", "map"),
        ("Result", "or_else") => ("Err", "or_else", "map_err"),
        _ => return,
    };
    if std_adt(cx, ty(tree, m.recv)) != m.of {
        return;
    }
    let arg = m.args[0];
    if ctor_fn(cx, tree, arg) == variant {
        cx.emit(&BIND, m.at, format!("using `{}.{bad}({variant})`, which is a no-op", m.of), vec![]);
        return;
    }
    let Some((_, body)) = closure(cx, tree, arg) else { return };
    let mut all = 0;
    let mut returns = vec![];
    let mut tries = false;
    each_own(cx, tree, body, &mut |y| {
        tries |= matches!(tree.exprs[y as usize].e, E::Try(..));
        if let E::Return(Some(v)) = tree.exprs[y as usize].e {
            returns.push(v);
        }
    });
    // `?` returns something else.
    if !tries && wraps(cx, tree, body, variant, &mut all) && returns.iter().all(|&v| wraps(cx, tree, v, variant, &mut all)) && all > 0 {
        let msg = format!("using `{}.{bad}(|x| {variant}(y))`, which is more succinctly expressed as `{good}(|x| y)`", m.of);
        cx.emit(&BIND, m.at, msg, vec![]);
    }
}

/// Whether all values that a body gives are built by the variant.
pub(super) fn wraps(cx: &Cx, tree: &Tree, x: Id, variant: &str, count: &mut u32) -> bool {
    let x = peel_block(tree, x);
    // What never gives a value does not count.
    if ty(tree, x) == ftl_types::ty::NEVER || matches!(tree.exprs[x as usize].e, E::Never(_) | E::Return(_) | E::Panic(_)) {
        return true;
    }
    if in_macro(cx, tree, x) {
        return false;
    }
    match tree.exprs[x as usize].e {
        E::If(_, a, Some(b)) => wraps(cx, tree, a, variant, count) && wraps(cx, tree, b, variant, count),
        E::Match(_, ref arms) => arms.iter().all(|a| wraps(cx, tree, a.2, variant, count)),
        E::Block(_, Some(y)) => wraps(cx, tree, y, variant, count),
        E::Block(_, None) => true,
        _ => match ctor(cx, tree, x) {
            Some((n, args)) if n == variant && args.len() == 1 => {
                *count += 1;
                !jumps(cx, tree, args[0])
            }
            _ => false,
        },
    }
}

pub(super) fn all_any<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let Some(f) = inner(cx, tree, m) else { return };
    if f.is("Iterator", "map") && f.args.len() == 1 && is_identity(cx, tree, m.args[0]) {
        let msg = format!("usage of `.map(...).{}(identity)`", m.name);
        cx.emit(&ALL_ANY, f.name_at, msg, vec![(crate::NOWHERE, format!("help: use `.{}(...)` instead", m.name))]);
    }
}

pub(super) fn some_filter<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) {
    let Some(("Some", _)) = ctor(cx, tree, m.recv) else { return };
    if !msrv(cx, 1, 62) || in_macro(cx, tree, m.recv) {
        return;
    }
    let E::Closure(n) = tree.exprs[strip(tree, m.args[0]) as usize].e else { return };
    let c = &cx.low.c.closures[n as usize];
    let (pats, body) = (c.pats.clone(), c.body);
    let [p] = pats[..] else { return };
    let unused = match tree.pats[p as usize].p {
        ftl_types::tree::P::Wild => true,
        ftl_types::tree::P::Bind(l, _, None) => !uses_local(cx, tree, body, l),
        _ => false,
    };
    if unused {
        cx.emit(&SOME_FILTER, m.at, "use of `Some(x).filter(|_| predicate)`", vec![(crate::NOWHERE, "help: consider using `bool::then_some` instead".into())]);
    }
}

pub static RULES: &[crate::Rule] = &[];
