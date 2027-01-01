//! A `match` that gives back what it looks at, and integer ranges that overlap in part.

use ftl_types::tree::{E, Id, P, Pid, Tree};

use crate::rules::mutil::*;
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, expr, lint, parents};

static NEEDLESS: Lint = lint("clippy::needless_match", Group::Complexity);
static OVERLAP: Lint = lint("clippy::match_overlapping_arm", Group::Style);

pub static RULES: &[Rule] = &[Rule { lints: &[&NEEDLESS, &OVERLAP], pass: Pass::Body(matches) }];

fn matches(cx: &mut Cx, tree: &Tree) {
    let mut up = None;
    for k in 0..tree.exprs.len() as Id {
        let at = tree.spans[k as usize];
        match tree.exprs[k as usize].e {
            E::Match(v, ref arms) if !macro_written(cx, at) => {
                needless_match(cx, tree, k, v, arms);
                overlapping_arm(cx, tree, v, arms);
            }
            E::If(c, _, Some(_)) if !macro_written(cx, at) => {
                let E::Let(_, v) = tree.exprs[c as usize].e else { continue };
                // Not as the `else` of another `if`.
                let up = up.get_or_insert_with(|| parents(tree));
                let p = up[k as usize];
                if p != Id::MAX && matches!(tree.exprs[p as usize].e, E::If(_, _, Some(e)) if e == k) {
                    continue;
                }
                if ty(tree, k) == ty(tree, v) && if_let_gives_back(cx, tree, k, v) {
                    let help = format!("help: replace it with `{}`", text(cx, tree, v));
                    cx.emit(&NEEDLESS, at, "this if-let expression is unnecessary", vec![(NOWHERE, help)]);
                }
            }
            _ => {}
        }
    }
}

/// `if let A = x { A } else if let B = x { B } else { x }`.
fn if_let_gives_back(cx: &mut Cx, tree: &Tree, k: Id, v: Id) -> bool {
    let E::If(c, then, Some(other)) = tree.exprs[k as usize].e else { return false };
    let E::Let(pat, w) = tree.exprs[c as usize].e else { return false };
    if !(w == v || expr::same(cx, tree, v, w)) || !gives(cx, tree, pat, then) {
        return false;
    }
    let rest = peel_block(tree, other);
    match tree.exprs[rest as usize].e {
        E::If(..) => if_let_gives_back(cx, tree, rest, v),
        _ => {
            let none = matches!(ctor(cx, tree, rest), Some(("None", ref a)) if a.is_empty()) && option_of(cx, ty(tree, v)).is_some();
            none || same_value(cx, tree, v, rest)
        }
    }
}

/// The value without blocks and a `return` that only gives it.
fn given(tree: &Tree, mut x: Id) -> Id {
    loop {
        x = peel_block(tree, x);
        match tree.exprs[x as usize].e {
            E::Block(ref stmts, None) => match stmts[..] {
                [ftl_types::tree::Stmt::Expr(y)] => x = y,
                _ => return x,
            },
            _ => return x,
        }
    }
}

/// Whether the body builds what the pattern takes apart.
fn gives(cx: &Cx, tree: &Tree, pat: Pid, body: Id) -> bool {
    let body = given(tree, body);
    match (&tree.pats[pat as usize].p, &tree.exprs[body as usize].e) {
        (P::Value(a), E::Int(n)) => matches!(tree.exprs[*a as usize].e, E::Int(m) if m == *n),
        (P::Value(a), E::Const(d, _)) => matches!(tree.exprs[*a as usize].e, E::Const(e, _) if e == *d),
        (P::Wild, _) => false,
        (P::Value(a), E::Str(s)) => matches!(tree.exprs[strip(tree, *a) as usize].e, E::Str(ref t) if t == s),
        _ => tree.pats[pat as usize].ty == ty(tree, body) && same_as_pat(cx, tree, pat, body),
    }
}

fn same_value(cx: &mut Cx, tree: &Tree, a: Id, b: Id) -> bool {
    expr::same(cx, tree, a, given(tree, b))
}

fn needless_match(cx: &mut Cx, tree: &Tree, k: Id, v: Id, arms: &[(Pid, Option<Id>, Id)]) {
    if arms.len() < 2 || ty(tree, k) != ty(tree, v) {
        return;
    }
    for &(p, guard, body) in arms {
        if guard.is_some_and(|g| !pure(cx, tree, g)) {
            return;
        }
        let same = match tree.pats[p as usize].p {
            P::Wild => same_value(cx, tree, v, body),
            _ => gives(cx, tree, p, body),
        };
        if !same {
            return;
        }
    }
    let help = format!("help: replace it with `{}`", text(cx, tree, v));
    cx.emit(&NEEDLESS, tree.spans[k as usize], "this match expression is unnecessary", vec![(NOWHERE, help)]);
}

/// `match n { 1..=10 => .., 5..=15 => .. }`.
fn overlapping_arm(cx: &mut Cx, tree: &Tree, v: Id, arms: &[(Pid, Option<Id>, Id)]) {
    let t = ty(tree, v);
    if arms.len() < 2 || !expr::is_integer(cx, t) {
        return;
    }
    let Some(bits) = expr::bits(cx, t) else { return };
    if bits >= 127 {
        return;
    }
    let signed = expr::is_signed(cx, t);
    let (min, max) = if signed { (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1) } else { (0, (1i128 << bits) - 1) };
    // Start, end, whether the end is in it, and the pattern.
    let mut ranges: Vec<(i128, i128, bool, Pid)> = vec![];
    for &(p, guard, _) in arms {
        if guard.is_some() {
            continue;
        }
        match tree.pats[p as usize].p {
            P::Range(lo, hi, inclusive) => {
                let lo = match lo {
                    Some(x) => expr::int(cx, tree, x),
                    None => Some(min),
                };
                let (hi, inclusive) = match hi {
                    Some(x) => (expr::int(cx, tree, x), inclusive),
                    None => (Some(max), true),
                };
                let (Some(lo), Some(hi)) = (lo, hi) else { return };
                ranges.push((lo, hi, inclusive, p));
            }
            P::Value(x) => {
                let Some(n) = expr::int(cx, tree, x) else { return };
                ranges.push((n, n, true, p));
            }
            _ => {}
        }
    }
    // The bounds in order: where one ends that did not start last, the two overlap.
    let mut bounds: Vec<(i128, u8, usize)> = vec![];
    for (i, r) in ranges.iter().enumerate() {
        bounds.push((r.0, 1, i));
        bounds.push((r.1, if r.2 { 2 } else { 0 }, i));
    }
    bounds.sort_by_key(|b| (b.0, b.1));
    let mut started: Vec<usize> = vec![];
    for (_, kind, i) in bounds {
        if kind == 1 {
            started.push(i);
            continue;
        }
        let mut other = None;
        while let Some(j) = started.pop() {
            let (a, b) = (&ranges[j], &ranges[i]);
            if (a.0, a.1, a.2) == (b.0, b.1, b.2) {
                break;
            }
            other = Some(j);
        }
        if let Some(j) = other {
            let (first, second) = (tree.pat_spans[ranges[i].3 as usize], tree.pat_spans[ranges[j].3 as usize]);
            if !macro_written(cx, first) {
                cx.emit(&OVERLAP, first, "some ranges overlap", vec![(second, "note: overlaps with this".into())]);
            }
            return;
        }
    }
}
