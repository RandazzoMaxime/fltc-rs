//! `manual_pattern_char_comparison` and `manual_ignore_case_cmp`: comparisons of characters written by hand.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, P, Pid, Tree};
use ftl_types::ty::{CHAR, Kind};

use super::mutil::{closure, local, mcall, node_kind, pat_local, peeled, strip, text};
use crate::expr::{at, binary};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static PATTERN: Lint = lint("clippy::manual_pattern_char_comparison", Group::Style);
static CASE: Lint = lint("clippy::manual_ignore_case_cmp", Group::Perf);

pub static RULES: &[Rule] = &[Rule { lints: &[&PATTERN, &CASE], pass: Pass::Body(run) }];

const METHODS: [&str; 20] = [
    "contains", "starts_with", "ends_with", "find", "rfind", "split", "split_inclusive", "rsplit", "split_terminator", "rsplit_terminator",
    "split_once", "rsplit_once", "matches", "rmatches", "match_indices", "rmatch_indices", "trim_start_matches", "trim_end_matches", "replace", "replacen",
];

fn chars_of(tree: &Tree, p: Pid) -> bool {
    match tree.pats[p as usize].p {
        P::Value(v) => tree.exprs[v as usize].ty == CHAR,
        P::Or(ref l) => l.iter().all(|&p| chars_of(tree, p)),
        _ => false,
    }
}

/// Whether `x` only compares the parameter with characters: how many comparisons.
fn compares(cx: &Cx, tree: &Tree, x: Id, param: u32) -> Option<usize> {
    let x = super::mutil::peel_block(tree, x);
    if let Some((op, a, b)) = binary(cx, tree, x) {
        return match op {
            K::LogicOr => Some(compares(cx, tree, a, param)? + compares(cx, tree, b, param)?),
            K::Eq => {
                let other = match (local(tree, a), local(tree, b)) {
                    (Some(l), _) if l == param => b,
                    (_, Some(l)) if l == param => a,
                    _ => return None,
                };
                let other = strip(tree, other);
                let cheap = matches!(tree.exprs[other as usize].e, E::Int(_) | E::Local(_) | E::Const(..));
                (tree.exprs[other as usize].ty == CHAR && cheap && !cx.macro_written(at(tree, other))).then_some(1)
            }
            _ => None,
        };
    }
    // `matches!(c, 'a' | 'b')`
    let E::Match(of, ref arms) = tree.exprs[x as usize].e else { return None };
    let matches = cx.macro_written(at(tree, x)) && arms.len() == 2 && arms[0].1.is_none() && local(tree, of) == Some(param);
    (matches && chars_of(tree, arms[0].0)).then_some(2)
}

/// `x.to_ascii_lowercase()` of something that `eq_ignore_ascii_case` takes: whether lower, and whether by value.
fn cased(cx: &mut Cx, tree: &Tree, x: Id) -> Option<(bool, Id, bool)> {
    let m = mcall(cx, tree, x)?;
    let lower = match m.name {
        "to_ascii_lowercase" => true,
        "to_ascii_uppercase" => false,
        _ => return None,
    };
    if !m.std {
        return None;
    }
    let t = tree.exprs[m.recv as usize].ty;
    let name = peeled(cx, t);
    let value = t == CHAR || matches!(name, "u8" | "Vec" | "String");
    (value || matches!(name, "str" | "slice" | "OsStr" | "OsString")).then_some((lower, m.recv, value))
}

fn run(cx: &mut Cx, tree: &Tree) {
    for k in 0..tree.exprs.len() as Id {
        if cx.macro_written(at(tree, k)) {
            continue;
        }
        if let Some(m) = mcall(cx, tree, k)
            && m.std
            && m.of == "str"
        {
            let position = usize::from(matches!(m.name, "splitn" | "rsplitn"));
            if !METHODS.contains(&m.name) && position == 0 {
                continue;
            }
            let Some(&arg) = m.args.get(position) else { continue };
            let Some((pats, body)) = closure(cx, tree, arg) else { continue };
            let Some(param) = pats.first().and_then(|&p| pat_local(tree, p)) else { continue };
            let Some(n) = compares(cx, tree, body, param) else { continue };
            if n > 1 && !cx.msrv_is(1, 58) {
                continue;
            }
            let what = if n == 1 { "a `char`" } else { "an array of `char`" };
            let help = format!("help: consider using {what}");
            cx.emit(&PATTERN, at(tree, arg), "this manual char comparison can be written more succinctly", vec![(NOWHERE, help)]);
            continue;
        }
        let Some((op @ (K::Eq | K::Ne), a, b)) = binary(cx, tree, k) else { continue };
        let literal = |x: Id| node_kind(cx, at(tree, x)) == K::Literal;
        let (la, lb) = (literal(a), literal(b));
        let (left, right) = (cased(cx, tree, a), cased(cx, tree, b));
        let (first, second, by_ref) = match (left, right) {
            (Some(l), Some(r)) if l.0 == r.0 => (l.1, r.1, r.2),
            (Some(l), None) if lb => (l.1, b, matches!(cx.kind(tree.exprs[b as usize].ty), Kind::Prim(_))),
            (None, Some(r)) if la => (a, r.1, r.2),
            _ => continue,
        };
        let not = if op == K::Ne { "!" } else { "" };
        let and = if by_ref { "&" } else { "" };
        let help = format!("help: consider using `.eq_ignore_ascii_case()` instead: `{not}{}.eq_ignore_ascii_case({and}{})`", text(cx, tree, first), text(cx, tree, second));
        cx.emit(&CASE, at(tree, k), "manual case-insensitive ASCII comparison", vec![(NOWHERE, help)]);
    }
}
