//! `manual_strip` and `manual_retain`.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, P, Tree};

use super::mutil::{closure, mcall, same, std_adt, strip, text};
use crate::expr::{at, subtree};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint, syntax};

static STRIP: Lint = lint("clippy::manual_strip", Group::Complexity);
static RETAIN: Lint = lint("clippy::manual_retain", Group::Perf);

pub static RULES: &[Rule] = &[Rule { lints: &[&STRIP, &RETAIN], pass: Pass::Body(run) }];

fn source<'a>(cx: &Cx<'_, 'a>, a: u32, x: u32) -> &'a str {
    syntax::snippet(cx.low.c.r.s, a, x)
}

/// Whether `n`, as written, is the length of the pattern `pat`.
fn is_length(n: &str, pat: &str) -> bool {
    // The text of a node may stop before the parentheses of a call.
    let bare = n.trim_end_matches(['(', ')']);
    if bare == format!("{pat}.len") || bare == format!("{pat}.len_utf8") {
        return true;
    }
    if n == format!("{pat}.len()") {
        return true;
    }
    if pat.starts_with('\'') {
        let c = pat.trim_matches('\'');
        return n == format!("{pat}.len_utf8()") || !c.starts_with('\\') && n.parse() == Ok(c.len());
    }
    let literal = pat.strip_prefix('"').and_then(|p| p.strip_suffix('"')).filter(|p| !p.contains('\\'));
    literal.is_some_and(|p| n.parse() == Ok(p.len())) || pat.starts_with(char::is_alphabetic) && n == format!("{pat}.len_utf8()")
}

fn stripping(cx: &mut Cx, tree: &Tree, k: Id) {
    let E::If(cond, then, _) = tree.exprs[k as usize].e else { return };
    let Some(m) = mcall(cx, tree, cond) else { return };
    let prefix = match m.name {
        "starts_with" => true,
        "ends_with" => false,
        _ => return,
    };
    if !m.std || m.of != "str" || m.args.len() != 1 || !cx.msrv_is(1, 45) {
        return;
    }
    let local = match tree.exprs[m.recv as usize].e {
        E::Local(l) => Some(l),
        E::Const(..) | E::Static(_) => None,
        _ => return,
    };
    let inside = subtree(cx, tree, then);
    let changed = inside.iter().any(|&x| {
        let to = match tree.exprs[x as usize].e {
            E::Assign(to, _) | E::AssignOp(_, to, _) | E::Ref(true, to) => strip(tree, to),
            _ => return false,
        };
        local.is_some() && matches!(tree.exprs[to as usize].e, E::Local(l) if Some(l) == local)
    });
    if changed {
        return;
    }
    let target = text(cx, tree, m.recv);
    let pattern = text(cx, tree, m.args[0]);
    let (a, x) = at(tree, then);
    let ast = cx.ast(a);
    if cx.from_macro(a) {
        return;
    }
    let mut found = vec![];
    syntax::walk(ast, x, &mut |y| {
        let n = ast.nodes[y as usize];
        if n.kind == K::Index && n.b != 0 && source(cx, a, n.a) == target {
            let range = ast.nodes[n.b as usize];
            let hit = range.kind == K::Range
                && if prefix {
                    range.a != 0 && range.b == 0 && is_length(source(cx, a, range.a), pattern)
                } else {
                    range.a == 0 && range.b != 0 && source(cx, a, range.b).strip_prefix(&format!("{target}.len() - ")).is_some_and(|n| is_length(n, pattern))
                };
            if hit {
                found.push(y);
            }
        }
        true
    });
    found.sort_unstable_by_key(|&y| ast.nodes[y as usize].tok);
    if let Some(&first) = found.first() {
        let word = if prefix { "prefix" } else { "suffix" };
        let note = (at(tree, cond), format!("note: the {word} was tested here"));
        cx.emit(&STRIP, (a, first), format!("stripping a {word} manually"), vec![note]);
    }
}

/// `x = x.into_iter().filter(p).collect()`, or `.iter().filter(p).cloned().collect()`.
fn retaining(cx: &mut Cx, tree: &Tree, k: Id) {
    let E::Assign(left, right) = tree.exprs[k as usize].e else { return };
    let Some(collect) = mcall(cx, tree, right) else { return };
    if !collect.is("Iterator", "collect") || !collect.args.is_empty() {
        return;
    }
    // With a turbofish, the type that is collected may be another one.
    if text(cx, tree, right).contains("collect::<") {
        return;
    }
    let Some(mut filter) = mcall(cx, tree, collect.recv) else { return };
    let copied = filter.is("Iterator", "copied") || filter.is("Iterator", "cloned");
    if copied {
        let Some(inner) = mcall(cx, tree, filter.recv) else { return };
        filter = inner;
    }
    if !filter.is("Iterator", "filter") || filter.args.len() != 1 {
        return;
    }
    let Some(source) = mcall(cx, tree, filter.recv) else { return };
    if !source.std || source.name != if copied { "iter" } else { "into_iter" } || !same(cx, tree, left, source.recv) {
        return;
    }
    let t = cx.peel(tree.exprs[left as usize].ty);
    let (ok, map) = match std_adt(cx, t) {
        "Vec" | "VecDeque" => (true, false),
        "BinaryHeap" => (cx.msrv_is(1, 70), false),
        "HashSet" | "HashMap" => (cx.msrv_is(1, 18), std_adt(cx, t) == "HashMap"),
        "BTreeSet" | "BTreeMap" => (cx.msrv_is(1, 53), std_adt(cx, t) == "BTreeMap"),
        _ => return,
    };
    let Some((pats, _)) = closure(cx, tree, filter.args[0]) else { return };
    let [param] = pats[..] else { return };
    let pattern = &tree.pats[plain(tree, param) as usize].p;
    let fits = if copied { matches!(tree.pats[param as usize].p, P::Deref(_)) || matches!(pattern, P::Tuple(l) if l.len() == 2) } else { !map || matches!(pattern, P::Tuple(l) if l.len() == 2) };
    if ok && fits && !cx.macro_written(at(tree, k)) {
        let help = "help: consider calling `.retain()` instead";
        cx.emit(&RETAIN, at(tree, k), "this expression can be written more simply using `.retain()`", vec![(NOWHERE, help.into())]);
    }
}

/// The pattern itself, without the `&` in front.
pub fn plain(tree: &Tree, p: ftl_types::tree::Pid) -> ftl_types::tree::Pid {
    crate::expr::without_deref(tree, p)
}

fn run(cx: &mut Cx, tree: &Tree) {
    for k in 0..tree.exprs.len() as Id {
        if cx.macro_written(at(tree, k)) {
            continue;
        }
        stripping(cx, tree, k);
        retaining(cx, tree, k);
    }
}
