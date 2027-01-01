//! A `match` or `if let` on `Option` or `Result` that one of their methods says.

use ftl_syntax::Kind as K;
use ftl_types::tree::{By, E, Id, P, Pid, Tree};

use crate::expr::{self, ty, written};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static UNWRAP_OR: Lint = lint("clippy::manual_unwrap_or", Group::Complexity);
static UNWRAP_OR_DEFAULT: Lint = lint("clippy::manual_unwrap_or_default", Group::Suspicious);

pub static RULES: &[Rule] = &[Rule { lints: &[&UNWRAP_OR, &UNWRAP_OR_DEFAULT], pass: Pass::Body(options) }];

/// The two ways of a `match` or `if let`: the value taken from the first, and the two bodies.
struct Ways {
    /// The local that the pattern of the full way binds, by value.
    bound: u32,
    scrutinee: Id,
    full: Id,
    empty: Id,
    form: &'static str,
    /// Whether it is of `Option`.
    option: bool,
}

fn options(cx: &mut Cx, tree: &Tree) {
    if expr::in_const(cx) {
        return;
    }
    for k in expr::walk(cx, tree).order {
        let Some(ways) = ways(cx, tree, k) else { continue };
        unwrap_or(cx, tree, k, &ways);
    }
}

fn pattern(cx: &Cx, tree: &Tree, p: Pid) -> Option<(&'static str, Option<Pid>)> {
    match tree.pats[expr::without_deref(tree, p) as usize].p {
        P::Wild => Some(("_", None)),
        P::Adt(d, ref fields) if cx.crate_of(d) == "core" => {
            let name = ["Some", "None", "Ok", "Err"].into_iter().find(|&n| n == cx.name(d))?;
            Some((name, fields.first().map(|f| f.1)))
        }
        _ => None,
    }
}

fn ways(cx: &mut Cx, tree: &Tree, k: Id) -> Option<Ways> {
    let (a, node) = expr::at(tree, k);
    let kind = cx.ast(a).nodes[node as usize].kind;
    if !written(cx, tree, k) || !matches!(kind, K::Match | K::If) {
        return None;
    }
    let (scrutinee, first, one, two, other, form) = match tree.exprs[k as usize].e {
        E::Match(value, ref arms) => {
            let &[(p, None, first), (q, None, second)] = &arms[..] else { return None };
            (value, p, first, second, Some(q), if kind == K::If { "if let" } else { "match" })
        }
        E::If(condition, then, Some(els)) => {
            let E::Let(p, value) = tree.exprs[condition as usize].e else { return None };
            (value, p, then, els, None, "if let")
        }
        _ => return None,
    };
    let full_of = |name: &str| matches!(name, "Some" | "Ok");
    let (mut full_pattern, mut full, mut empty) = (first, one, two);
    let mut rest = other.and_then(|q| pattern(cx, tree, q));
    if !pattern(cx, tree, first).is_some_and(|p| full_of(p.0)) {
        // The other way round, where the rest is not `_`.
        let q = other?;
        let empty_one = pattern(cx, tree, first)?;
        if empty_one.0 == "_" {
            return None;
        }
        (full_pattern, full, empty, rest) = (q, two, one, Some(empty_one));
    }
    let (name, inner) = pattern(cx, tree, full_pattern)?;
    let option = name == "Some";
    if !full_of(name) || rest.is_some_and(|r| r.0 != "_" && r.0 != if option { "None" } else { "Err" }) {
        return None;
    }
    let P::Bind(bound, By::Value, None) = tree.pats[inner? as usize].p else { return None };
    Some(Ways { bound, scrutinee, full, empty, form, option })
}

fn peel(tree: &Tree, mut x: Id) -> Id {
    while let E::Block(ref stmts, Some(end)) = tree.exprs[x as usize].e {
        if !stmts.is_empty() {
            break;
        }
        x = end;
    }
    x
}

/// A literal, a constant, or a tuple or array of them.
fn constant(cx: &mut Cx, tree: &Tree, x: Id) -> bool {
    if expr::constant(cx, tree, x).is_some() || matches!(tree.exprs[x as usize].e, E::Const(..)) {
        return true;
    }
    match tree.exprs[x as usize].e {
        E::Tuple(ref l) | E::Array(ref l) => l.iter().copied().all(|y| constant(cx, tree, y)),
        E::Ref(_, y) | E::Coerce(y) => constant(cx, tree, y),
        _ => expr::node(cx, tree, x) == K::Literal,
    }
}

/// Whether the value is what `Default` gives.
fn is_default(cx: &mut Cx, tree: &Tree, x: Id) -> bool {
    let (a, n) = expr::at(tree, x);
    let text = crate::syntax::snippet(cx.low.c.r.s, a, n);
    matches!(text, "0" | "false" | "\"\"" | "0.0" | "String::new()" | "Vec::new()" | "vec![]" | "[]" | "\"\".to_string()" | "\"\".into()")
        || text.ends_with("::default()") && !text.contains(' ')
}

fn unwrap_or(cx: &mut Cx, tree: &Tree, k: Id, w: &Ways) {
    let full = peel(tree, w.full);
    if !matches!(tree.exprs[full as usize].e, E::Local(l) if l == w.bound) || ty(tree, w.full) != ty(tree, w.empty) {
        return;
    }
    let empty = peel(tree, w.empty);
    if !written(cx, tree, w.scrutinee) {
        return;
    }
    // A `Result` that is used later cannot be moved.
    let receiver = expr::snippet(cx, tree, w.scrutinee);
    if !w.option && matches!(tree.exprs[expr::unadjusted(tree, w.scrutinee) as usize].e, E::Local(_)) {
        return;
    }
    let default = is_default(cx, tree, empty);
    let of = if w.option { "Option" } else { "Result" };
    if default && cx.msrv_is(1, 16) {
        let text = format!("{} can be simplified with `.unwrap_or_default()`", w.form);
        let help = format!("help: replace it with: `{receiver}.unwrap_or_default()`");
        cx.emit(&UNWRAP_OR_DEFAULT, expr::at(tree, k), text, vec![(NOWHERE, help)]);
    } else if constant(cx, tree, empty) {
        let help = format!("help: replace with: `{receiver}.unwrap_or({})`", expr::snippet(cx, tree, empty));
        cx.emit(&UNWRAP_OR, expr::at(tree, k), format!("this pattern reimplements `{of}::unwrap_or`"), vec![(NOWHERE, help)]);
    }
}
