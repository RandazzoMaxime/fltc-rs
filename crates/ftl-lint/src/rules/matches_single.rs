//! A `match` of which all but one arm do nothing, and patterns that say more than needed.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, P, Pid, Tree};
use ftl_types::ty::Kind;

use crate::expr::{self, Written, ty, written};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint, syntax};

static SINGLE: Lint = lint("clippy::single_match", Group::Style);
static SINGLE_ELSE: Lint = lint("clippy::single_match_else", Group::Pedantic);
static WILD_OR: Lint = lint("clippy::wildcard_in_or_patterns", Group::Complexity);
static REF_PATS: Lint = lint("clippy::match_ref_pats", Group::Style);

pub static RULES: &[Rule] = &[Rule { lints: &[&SINGLE, &SINGLE_ELSE, &WILD_OR, &REF_PATS], pass: Pass::Body(matches) }];

fn matches(cx: &mut Cx, tree: &Tree) {
    for k in expr::walk(cx, tree).order {
        let Some(m) = expr::written_match(cx, tree, k) else { continue };
        single(cx, tree, k, &m);
        // Another variant may come, for which the `_` is there.
        let E::Match(scrutinee, _) = tree.exprs[k as usize].e else { continue };
        let open = match cx.kind(cx.peel(ty(tree, scrutinee))) {
            Kind::Adt(d, _) => cx.low.attribute(d, "non_exhaustive").is_some(),
            _ => false,
        };
        if !open {
            wild_or(cx, &m);
        }
        ref_pats(cx, tree, &m);
    }
}

fn wild_or(cx: &mut Cx, m: &Written) {
    let (a, _) = m.at;
    for &(pattern, _, _) in &m.arms {
        let n = cx.ast(a).nodes[pattern as usize];
        if n.kind != K::Or {
            continue;
        }
        if cx.ast(a).list(n.a).iter().any(|&p| cx.ast(a).nodes[p as usize].kind == K::Wild) {
            let text = "wildcard pattern covers any other pattern as it will match anyway. Consider handling it separately";
            cx.emit(&WILD_OR, (a, pattern), text, vec![]);
        }
    }
}

fn ref_pats(cx: &mut Cx, tree: &Tree, m: &Written) {
    let (a, node) = m.at;
    let mut references = 0;
    for &(pattern, _, _) in &m.arms {
        let text = syntax::snippet(cx.low.c.r.s, a, pattern);
        if text.starts_with('&') && !text.starts_with("&&") {
            references += 1;
        } else if cx.ast(a).nodes[pattern as usize].kind != K::Wild {
            return;
        }
    }
    if references < 2 {
        return;
    }
    let _ = tree;
    let scrutinee = syntax::snippet(cx.low.c.r.s, a, m.scrutinee);
    let text = if scrutinee.starts_with('&') {
        "you don't need to add `&` to both the expression and the patterns"
    } else {
        "you don't need to add `&` to all patterns"
    };
    let help = "help: instead of prefixing all patterns with `&`, you can dereference the expression".to_string();
    cx.emit(&REF_PATS, (a, node), text, vec![(NOWHERE, help)]);
}

/// Whether the pattern matches all of a type that may get more variants.
fn wild(cx: &mut Cx, tree: &Tree, p: Pid) -> bool {
    match tree.pats[p as usize].p {
        P::Wild | P::Range(..) | P::Value(_) => true,
        P::Bind(_, _, sub) => sub.is_none_or(|s| wild(cx, tree, s)),
        P::Deref(q) => wild(cx, tree, q),
        P::Or(ref l) => l.clone().iter().any(|&q| wild(cx, tree, q)),
        P::Tuple(ref l) => l.clone().iter().all(|&(_, q)| wild(cx, tree, q)),
        P::Slice(ref a, _, ref b) => {
            let all: Vec<Pid> = a.iter().chain(b).copied().collect();
            all.into_iter().all(|q| wild(cx, tree, q))
        }
        P::Adt(d, ref fields) => {
            let fields = fields.clone();
            let structure = cx.def(d).kind != K::Variant;
            let option = !structure && cx.crate_of(d) == "core" && cx.name(cx.def(d).parent) == "Option";
            (structure || option && cx.name(d) == "Some") && fields.iter().all(|&(_, q)| wild(cx, tree, q))
        }
    }
}

/// The variant of `Result` that the pattern takes all of.
fn whole_result(cx: &mut Cx, tree: &Tree, p: Pid) -> Option<u32> {
    let P::Adt(d, ref fields) = tree.pats[expr::without_deref(tree, p) as usize].p else { return None };
    let fields = fields.clone();
    let result = cx.def(d).kind == K::Variant && cx.crate_of(d) == "core" && cx.name(cx.def(d).parent) == "Result";
    (result && fields.iter().all(|&(_, q)| wild(cx, tree, q))).then_some(d)
}

/// Whether the pattern has a name in it, and whether it has a variant of an enum.
fn inside(cx: &mut Cx, tree: &Tree, p: Pid) -> (bool, bool) {
    let mut found = (false, false);
    let mut left = vec![p];
    while let Some(p) = left.pop() {
        match tree.pats[p as usize].p {
            P::Bind(..) => found.0 = true,
            P::Adt(d, ref l) => {
                found.1 |= cx.def(d).kind == K::Variant;
                left.extend(l.iter().map(|x| x.1));
            }
            P::Tuple(ref l) => left.extend(l.iter().map(|x| x.1)),
            P::Slice(ref a, b, ref c) => left.extend(a.iter().chain(&b).chain(c)),
            P::Or(ref l) => left.extend(l),
            P::Deref(q) => left.push(q),
            P::Value(x) => found.1 |= cx.adt(cx.peel(ty(tree, x))).is_some() && matches!(tree.exprs[x as usize].e, E::Adt(..)),
            _ => {}
        }
    }
    found
}

fn single(cx: &mut Cx, tree: &Tree, k: Id, m: &Written) {
    let E::Match(scrutinee, ref arms) = tree.exprs[k as usize].e else { return };
    let (a, node) = m.at;
    if arms.len() != 2 || arms.iter().any(|x| x.1.is_some()) || !written(cx, tree, k) {
        return;
    }
    let (first, second) = (arms[0].0, arms[1].0);
    if cx.ast(a).nodes[m.arms[0].0 as usize].kind == K::Or || m.arms.iter().any(|x| x.0 == 0) {
        return;
    }
    let body = m.arms[1].2;
    let b = cx.ast(a).nodes[body as usize];
    let text: String = syntax::snippet(cx.low.c.r.s, a, body).chars().filter(|c| !c.is_whitespace()).collect();
    let unit = text == "()" || text == "{}";
    let els = if unit {
        false
    } else if b.kind == K::Block {
        let statements = if b.a == 0 { 0 } else { cx.ast(a).list(b.a).len() };
        if statements == 1 {
            return;
        }
        true
    } else {
        return;
    };
    let (binds, has_enum) = inside(cx, tree, second);
    if binds {
        return;
    }
    if has_enum && !wild(cx, tree, second) && !wild(cx, tree, first) {
        let (one, two) = (whole_result(cx, tree, first), whole_result(cx, tree, second));
        if one.is_none() || two.is_none() || one == two {
            return;
        }
    }
    let lint = if els { &SINGLE_ELSE } else { &SINGLE };
    // Comparing is possible where the pattern is a constant of a type with a plain `==`.
    let t = cx.peel(ty(tree, scrutinee));
    let plain = expr::prim_name(cx, t).is_some_and(|n| !n.starts_with('f')) || matches!(cx.kind(t), Kind::Prim(_)) && cx.low.c.show(t) == "str";
    let constant = plain && matches!(tree.pats[expr::without_deref(tree, first) as usize].p, P::Value(_));
    let text = if constant {
        "you seem to be trying to use `match` for an equality check. Consider using `if`"
    } else {
        "you seem to be trying to use `match` for destructuring a single pattern. Consider using `if let`"
    };
    cx.emit(lint, (a, node), text, vec![]);
}
