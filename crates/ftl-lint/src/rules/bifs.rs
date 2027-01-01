//! `if` that says less than it seems to, and `..base` that adds nothing.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Stmt, Tree};

use super::bcommon::{between, commented, literal_bool, node, peel, span, std_variant, tokens};
use crate::{Cx, Group, Lint, Pass, Rule, lint, parents};

static NEEDLESS_BOOL: Lint = lint("clippy::needless_bool", Group::Complexity);
static NEEDLESS_BOOL_ASSIGN: Lint = lint("clippy::needless_bool_assign", Group::Complexity);
static IF_SAME: Lint = lint("clippy::if_same_then_else", Group::Style);
static NEEDLESS_UPDATE: Lint = lint("clippy::needless_update", Group::Complexity);

pub static RULES: &[Rule] = &[
    Rule { lints: &[&NEEDLESS_BOOL, &NEEDLESS_BOOL_ASSIGN], pass: Pass::Body(needless_bool) },
    Rule { lints: &[&IF_SAME], pass: Pass::Body(if_same) },
    Rule { lints: &[&NEEDLESS_UPDATE], pass: Pass::Body(needless_update) },
];

/// An `if` without `let` that was written as one.
fn written_if(cx: &Cx, tree: &Tree, k: Id) -> Option<(Id, Id, Option<Id>)> {
    let E::If(cond, then, other) = tree.exprs[k as usize].e else { return None };
    let (a, n) = node(cx, tree, k);
    (n.kind == K::If && !cx.from_macro(a) && !has_let(tree, cond)).then_some((cond, then, other))
}

fn has_let(tree: &Tree, x: Id) -> bool {
    match tree.exprs[x as usize].e {
        E::Let(..) => true,
        E::And(a, b) | E::Or(a, b) => has_let(tree, a) || has_let(tree, b),
        _ => false,
    }
}

/// `true`, or `return true`: whether it returns, and the value.
fn bool_of(cx: &Cx, tree: &Tree, block: Id) -> Option<(bool, bool)> {
    match tree.exprs[peel(tree, block, true) as usize].e {
        E::Return(Some(v)) => Some((true, literal_bool(cx, tree, peel(tree, v, false))?)),
        _ => Some((false, literal_bool(cx, tree, peel(tree, block, false))?)),
    }
}

/// `true`, `Ok(true)`: the constructor around, if any, and the value.
fn wrapped<'a>(cx: &Cx<'_, 'a>, tree: &Tree, x: Id) -> Option<(Option<&'a str>, bool)> {
    let x = peel(tree, x, false);
    if let Some(b) = literal_bool(cx, tree, x) {
        return Some((None, b));
    }
    let (name, args) = std_variant(cx, tree, x)?;
    let [one] = args[..] else { return None };
    Some((Some(name), literal_bool(cx, tree, peel(tree, one, false))?))
}

fn needless_bool(cx: &mut Cx, tree: &Tree) {
    for (k, x) in tree.exprs.iter().enumerate() {
        match &x.e {
            E::If(..) => {
                let Some((_, then, Some(other))) = written_if(cx, tree, k as Id) else { continue };
                let at = tree.spans[k];
                if commented(cx, at.0, at.1) {
                    continue;
                }
                if let (Some(a), Some(b)) = (bool_of(cx, tree, then), bool_of(cx, tree, other))
                    && a.0 == b.0
                {
                    let text = match (a.1, b.1) {
                        (true, true) => "this if-then-else expression will always return true",
                        (false, false) => "this if-then-else expression will always return false",
                        _ => "this if-then-else expression returns a bool literal",
                    };
                    cx.emit(&NEEDLESS_BOOL, at, text, vec![]);
                }
                let assigned = |block: Id| {
                    let E::Assign(to, v) = tree.exprs[peel(tree, block, true) as usize].e else { return None };
                    literal_bool(cx, tree, peel(tree, v, false))?;
                    let (a, n) = tree.spans[to as usize];
                    Some(tokens(cx, a, n))
                };
                if let (Some(a), Some(b)) = (assigned(then), assigned(other))
                    && a == b
                {
                    cx.emit(&NEEDLESS_BOOL_ASSIGN, at, "this if-then-else expression assigns a bool literal", vec![]);
                }
            }
            E::Block(stmts, Some(tail)) => guard(cx, tree, stmts, *tail),
            _ => {}
        }
    }
}

/// `if c { return true; } false`
fn guard(cx: &mut Cx, tree: &Tree, stmts: &[Stmt], tail: Id) {
    let Some(&Stmt::Expr(last)) = stmts.last() else { return };
    let Some((_, then, None)) = written_if(cx, tree, last) else { return };
    let returned = |b: Id| match tree.exprs[peel(tree, b, true) as usize].e {
        E::Return(v) => v,
        _ => None,
    };
    let Some(value) = returned(then) else { return };
    let (Some(a), Some(b)) = (wrapped(cx, tree, value), wrapped(cx, tree, tail)) else { return };
    if a.0 != b.0 || a.1 == b.1 {
        return;
    }
    // After another guard of the same kind nothing gets shorter.
    if let [.., Stmt::Expr(before), _] = stmts
        && let Some((_, t, None)) = written_if(cx, tree, *before)
        && returned(t).is_some()
    {
        return;
    }
    let ((a, from), (b, to)) = (tree.spans[last as usize], tree.spans[tail as usize]);
    if a != b || cx.from_macro(b) {
        return;
    }
    let all = between(cx, a, span(cx, a, from).0, span(cx, a, to).0);
    // What `cfg` removed does not count, as clippy 1.101 has it.
    if commented(cx, a, from) || all.contains("//") || all.contains("/*") {
        return;
    }
    cx.emit(&NEEDLESS_BOOL, (a, from), "this `if` guard returns a bool literal and is followed by another", vec![]);
}

fn comments<'a>(cx: &Cx<'_, 'a>, a: u32, x: u32) -> Vec<&'a str> {
    let (first, last) = span(cx, a, x);
    between(cx, a, first, last).lines().filter_map(|l| l.find("//").or_else(|| l.find("/*")).map(|at| l[at..].trim_end())).collect()
}

/// Blocks of a chain of `if` and `else if` that are written the same.
fn if_same(cx: &mut Cx, tree: &Tree) {
    let mut up = None;
    for k in 0..tree.exprs.len() as Id {
        let Some((_, _, Some(_))) = written_if(cx, tree, k).or_else(|| match tree.exprs[k as usize].e {
            // The head of a chain may start with `if let`.
            E::If(c, t, e) if node(cx, tree, k).1.kind == K::If && !cx.from_macro(tree.spans[k as usize].0) => Some((c, t, e)),
            _ => None,
        }) else {
            continue;
        };
        let up = up.get_or_insert_with(|| parents(tree));
        let outer = up[k as usize];
        if outer != Id::MAX && matches!(tree.exprs[outer as usize].e, E::If(_, _, Some(e)) if e == k) {
            continue;
        }
        let (mut conds, mut blocks, mut x) = (vec![], vec![], k);
        while let E::If(c, t, e) = tree.exprs[x as usize].e {
            conds.push(c);
            blocks.push(t);
            match e {
                Some(e) => x = e,
                None => break,
            }
            if !matches!(tree.exprs[x as usize].e, E::If(..)) {
                blocks.push(x);
            }
        }
        for i in 0..blocks.len().saturating_sub(1) {
            if has_let(tree, conds[i]) || conds.get(i + 1).is_some_and(|&c| has_let(tree, c)) {
                continue;
            }
            let ((a, m), (b, n)) = (tree.spans[blocks[i] as usize], tree.spans[blocks[i + 1] as usize]);
            if cx.from_macro(a) || cx.from_macro(b) || cx.ast(a).nodes[m as usize].kind != K::Block || cx.ast(b).nodes[n as usize].kind != K::Block {
                continue;
            }
            let t = tokens(cx, a, m);
            // `todo!()` in both is what is left to write.
            // As clippy, which compares comments, too.
            if t == tokens(cx, b, n) && comments(cx, a, m) == comments(cx, b, n) && !t.iter().any(|w| matches!(w.1, "todo" | "unimplemented")) {
                let note = vec![((b, n), "note: same as this".to_string())];
                cx.emit(&IF_SAME, (a, m), "this `if` has identical blocks", note);
            }
        }
    }
}

fn needless_update(cx: &mut Cx, tree: &Tree) {
    for x in &tree.exprs {
        let E::Adt(d, ref fields, Some(base)) = x.e else { continue };
        let def = cx.def(d);
        if def.kind != K::Struct || def.node == 0 {
            continue;
        }
        let at = tree.spans[base as usize];
        let ast = cx.ast(def.ast);
        let body = cx.parts(d)[2];
        if cx.from_macro(at.0) || body == 0 || ast.nodes[body as usize].kind != K::Fields {
            continue;
        }
        let all = ast.list(ast.nodes[body as usize].a).iter().filter(|&&f| cx.low.c.r.strip(def.ast, f).is_some()).count();
        let open = !crate::around(cx, def.ast, def.node).into_iter().any(|l| ast.list(l).iter().any(|&k| cx.text_or(def.ast, ast.nodes[k as usize].tok + 1) == "non_exhaustive"));
        if open && fields.len() == all {
            cx.emit(&NEEDLESS_UPDATE, at, "struct update has no effect, all the fields in the struct have already been specified", vec![]);
        }
    }
}
