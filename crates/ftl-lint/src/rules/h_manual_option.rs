//! A `match` or `if let` on an `Option` that does what `map` or `filter` do.

use ftl_types::tree::{E, Id, P, Pid, Tree};
use ftl_types::ty::Kind;

use crate::rules::mutil::*;
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static MANUAL_MAP: Lint = lint("clippy::manual_map", Group::Style);
static MANUAL_FILTER: Lint = lint("clippy::manual_filter", Group::Complexity);

pub static RULES: &[Rule] = &[Rule { lints: &[&MANUAL_MAP, &MANUAL_FILTER], pass: Pass::Body(options) }];

/// The two ways of an `Option`: the scrutinee, the pattern for `Some`, whether `_` stands for `None`, and the
/// two bodies.
pub(super) fn two_ways(cx: &Cx, tree: &Tree, k: Id) -> Option<(Id, Pid, bool, Id, Id)> {
    match tree.exprs[k as usize].e {
        E::Match(v, ref arms) if arms.len() == 2 && arms.iter().all(|a| a.1.is_none()) => {
            let mut some = None;
            let mut none = None;
            for &(p, _, body) in arms {
                match option_pat(cx, tree, p)? {
                    (Some(inner), _) => some = Some((inner, body)),
                    (None, wild) => none = Some((wild, body)),
                }
            }
            let ((p, body), (wild, other)) = (some?, none?);
            Some((v, p, wild, body, other))
        }
        E::If(c, then, Some(other)) => {
            let E::Let(p, v) = tree.exprs[c as usize].e else { return None };
            let (Some(p), _) = option_pat(cx, tree, p)? else { return None };
            Some((v, p, true, then, other))
        }
        _ => None,
    }
}

/// `Some(p)` as `(Some(p), false)`, `None` as `(None, false)`, `_` as `(None, true)`.
fn option_pat(cx: &Cx, tree: &Tree, mut p: Pid) -> Option<(Option<Pid>, bool)> {
    while let P::Deref(q) = tree.pats[p as usize].p {
        p = q;
    }
    match tree.pats[p as usize].p {
        P::Wild => Some((None, true)),
        P::Adt(d, ref fields) => match (std_name(cx, d), &fields[..]) {
            ("Some", &[(_, q)]) => Some((Some(q), false)),
            ("None", []) => Some((None, false)),
            _ => None,
        },
        _ => None,
    }
}

fn is_none(cx: &Cx, tree: &Tree, x: Id) -> bool {
    matches!(ctor(cx, tree, x), Some(("None", ref a)) if a.is_empty())
}

fn some_of(cx: &Cx, tree: &Tree, x: Id) -> Option<Id> {
    match ctor(cx, tree, x) {
        Some(("Some", ref a)) if a.len() == 1 => Some(a[0]),
        _ => None,
    }
}

/// Whether the expression may go into a closure: nothing that leaves the function or a loop around it.
fn movable(cx: &Cx, tree: &Tree, x: Id) -> bool {
    let mut ok = true;
    each(cx, tree, x, &mut |y| {
        ok &= !matches!(tree.exprs[y as usize].e, E::Return(_) | E::Try(..) | E::Break(..) | E::Continue(_) | E::Await(_))
    });
    ok
}

/// What a closure could not borrow or move while the value that is matched is borrowed.
fn conflicts(cx: &Cx, tree: &Tree, scrutinee: Id, body: Id) -> bool {
    let mut locals = vec![];
    each(cx, tree, scrutinee, &mut |y| {
        if let E::Local(l) = tree.exprs[y as usize].e {
            locals.push(l);
        }
    });
    locals.into_iter().any(|l| uses_local(cx, tree, body, l))
}

/// A coercion of the value, or one that a generic call takes its type from, which the closure of `map` would
/// not make; or a call that says where it is from.
fn coerces(cx: &mut Cx, tree: &Tree, x: Id) -> bool {
    let (mut coercion, mut generic, mut tracked) = (false, false, false);
    each(cx, tree, x, &mut |y| match tree.exprs[y as usize].e {
        E::Coerce(_) | E::OverDeref(_) => coercion = true,
        E::Call(f, _) => {
            if let Kind::FnDef(d, args) = cx.kind(ty(tree, f)) {
                generic |= !cx.low.c.t.get(args).is_empty();
                let def = cx.def(d);
                tracked |= def.krate == cx.krate()
                    && def.node != 0
                    && crate::around(cx, def.ast, def.node).iter().any(|&l| cx.ast(def.ast).list(l).iter().any(|&a| crate::syntax::snippet(cx.low.c.r.s, def.ast, a).contains("track_caller")));
            }
        }
        _ => {}
    });
    // What is done to the value on its way out, as `&String` to `&str`.
    let mut top = x;
    let mut adjusted = false;
    while let E::Ref(_, y) | E::Deref(y) | E::OverDeref(y) | E::Coerce(y) = tree.exprs[top as usize].e {
        adjusted |= matches!(tree.exprs[top as usize].e, E::OverDeref(_) | E::Coerce(_));
        top = y;
    }
    coercion && generic || tracked || adjusted
}

fn binds_ref(tree: &Tree, p: Pid) -> bool {
    match tree.pats[p as usize].p {
        P::Bind(_, by, sub) => by != ftl_types::tree::By::Value || sub.is_some_and(|q| binds_ref(tree, q)),
        P::Tuple(ref l) | P::Adt(_, ref l) => l.iter().any(|f| binds_ref(tree, f.1)),
        P::Deref(q) => binds_ref(tree, q),
        _ => false,
    }
}

/// A field of something around that is taken by value, which a closure could not always do.
fn moves_part(cx: &mut Cx, tree: &Tree, x: Id, bound: Option<u32>) -> bool {
    let mut parts = vec![];
    let mut borrowed = vec![];
    each(cx, tree, x, &mut |y| match tree.exprs[y as usize].e {
        E::Field(..) | E::Deref(_) => parts.push(y),
        E::Ref(_, z) => borrowed.push(z),
        _ => {}
    });
    parts.into_iter().any(|y| !borrowed.contains(&y) && crate::expr::root_local(tree, y).is_some_and(|l| Some(l) != bound))
}

/// `opt.and_then(|x| if c { Some(x) } else { None })`.
fn and_then(cx: &mut Cx, tree: &Tree, k: Id) {
    let Some(m) = mcall(cx, tree, k) else { return };
    if !m.is("Option", "and_then") || m.args.len() != 1 {
        return;
    }
    let Some((pats, body)) = closure(cx, tree, m.args[0]) else { return };
    let [p] = pats[..] else { return };
    let Some(l) = pat_local(tree, p) else { return };
    let E::If(c, yes, Some(no)) = tree.exprs[body as usize].e else { return };
    // `filter` only lends what it holds.
    if matches!(cx.kind(tree.pats[p as usize].ty), Kind::Ref(_, _)) && crate::expr::changes(cx, tree, c, l) || matches!(cx.kind(tree.pats[p as usize].ty), Kind::Ref(true, _)) {
        return;
    }
    let same = |x: Id| some_of(cx, tree, x).is_some_and(|y| local(tree, y) == Some(l));
    let filters = same(yes) && is_none(cx, tree, no) || is_none(cx, tree, yes) && same(no);
    if filters && !matches!(tree.exprs[c as usize].e, E::Let(..)) && movable(cx, tree, c) && !crate::expr::changes(cx, tree, c, l) {
        cx.emit(&MANUAL_FILTER, m.at, "manual implementation of `Option::filter`", vec![(NOWHERE, "help: try `filter`".into())]);
    }
}

fn options(cx: &mut Cx, tree: &Tree) {
    // With `#[track_caller]` a closure would say another place.
    let def = cx.def(cx.d);
    let tracked = def.node != 0
        && crate::around(cx, def.ast, def.node).iter().any(|&l| cx.ast(def.ast).list(l).iter().any(|&x| crate::syntax::snippet(cx.low.c.r.s, def.ast, x).contains("track_caller")));
    if crate::expr::in_const(cx) || tracked {
        return;
    }
    for k in 0..tree.exprs.len() as Id {
        and_then(cx, tree, k);
        let Some((v, pat, wild, body, other)) = two_ways(cx, tree, k) else { continue };
        let at = tree.spans[k as usize];
        if macro_written(cx, at) || std_adt(cx, ty(tree, k)) != "Option" || !is_none(cx, tree, other) {
            continue;
        }
        let scrutinee = ty(tree, v);
        let inner = cx.peel(scrutinee);
        if std_adt(cx, inner) != "Option" || in_macro(cx, tree, body) {
            continue;
        }
        let binding = match tree.pats[pat as usize].p {
            P::Bind(l, by, None) => Some((l, by)),
            _ if !wild && crate::expr::irrefutable(cx, tree, pat) => None,
            _ => continue,
        };
        let by_ref = matches!(cx.kind(scrutinee), Kind::Ref(..)) || binding.is_some_and(|b| b.1 != ftl_types::tree::By::Value);
        let body = peel_block(tree, body);
        if let Some(e) = some_of(cx, tree, body) {
            // `map` does not coerce.
            // The lifetime of a trait object may be shortened only outside of a closure.
            let dynamic = cx.peel(ty(tree, e));
            if matches!(cx.kind(dynamic), Kind::Dyn(..))
                || coerces(cx, tree, e)
                || matches!(tree.exprs[body as usize].e, E::Coerce(_))
                || binding.is_none() && binds_ref(tree, pat)
                || moves_part(cx, tree, e, binding.map(|b| b.0))
                || ty(tree, e) == ftl_types::ty::UNIT
                || !movable(cx, tree, e)
                || by_ref && conflicts(cx, tree, v, e)
            {
                continue;
            }
            cx.emit(&MANUAL_MAP, at, "manual implementation of `Option::map`", vec![(NOWHERE, "help: try `map`".into())]);
            continue;
        }
        // `if c { Some(x) } else { None }`.
        let E::If(c, yes, Some(no)) = tree.exprs[body as usize].e else { continue };
        let Some((l, _)) = binding else { continue };
        let same = |x: Id| some_of(cx, tree, x).is_some_and(|y| local(tree, y) == Some(l));
        let is_filter = same(yes) && is_none(cx, tree, no) || is_none(cx, tree, yes) && same(no);
        if !is_filter
            || matches!(tree.exprs[c as usize].e, E::Let(..))
            || !movable(cx, tree, c)
            || crate::expr::changes(cx, tree, c, l)
            || by_ref && conflicts(cx, tree, v, c)
        {
            continue;
        }
        cx.emit(&MANUAL_FILTER, at, "manual implementation of `Option::filter`", vec![(NOWHERE, "help: try `filter`".into())]);
    }
}
