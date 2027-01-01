//! `builtin_type_shadow`, `manual_ok_err` and `ifs_same_cond`.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, P, Tree};

use super::mutil::{ctor, local, node_kind, pat_local, peel_block, pure, same, std_adt, std_name, text};
use crate::expr::at;
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static SHADOW: Lint = lint("clippy::builtin_type_shadow", Group::Style);
static OK_ERR: Lint = lint("clippy::manual_ok_err", Group::Complexity);
static SAME_COND: Lint = lint("clippy::ifs_same_cond", Group::Correctness);

pub static RULES: &[Rule] = &[
    Rule { lints: &[&SHADOW], pass: Pass::Item(generics) },
    Rule { lints: &[&OK_ERR, &SAME_COND], pass: Pass::Body(branches) },
];

fn generics(cx: &mut Cx) {
    let def = cx.def(cx.d);
    let position = match def.kind {
        K::Fn | K::Struct | K::Union | K::Enum | K::Trait | K::TypeAlias => 1,
        K::Impl => 0,
        _ => return,
    };
    if def.node == 0 || cx.from_macro(def.ast) {
        return;
    }
    let list = cx.parts(cx.d)[position];
    let ast = cx.ast(def.ast);
    if list == 0 || ast.nodes[list as usize].kind != K::Generics {
        return;
    }
    for &p in ast.list(ast.nodes[list as usize].a) {
        let n = ast.nodes[p as usize];
        let name = cx.text_or(def.ast, n.tok);
        if n.kind == K::TypeParam && ftl_resolve::PRIMITIVES.contains(&name) {
            cx.emit(&SHADOW, (def.ast, p), format!("this generic shadows the built-in type `{name}`"), vec![]);
        }
    }
}

/// `Ok(x)` or `Err(x)` of `Result` with a plain binding: whether `Ok`, and the local.
fn arm_of(cx: &Cx, tree: &Tree, p: ftl_types::tree::Pid) -> Option<(bool, u32)> {
    let P::Adt(d, ref fields) = tree.pats[p as usize].p else { return None };
    let ok = match std_name(cx, d) {
        "Ok" => true,
        "Err" => false,
        _ => return None,
    };
    Some((ok, pat_local(tree, fields.first()?.1)?))
}

/// Whether `x` is `Some(l)` with the value as it is.
fn some_of(cx: &Cx, tree: &Tree, x: Id, l: u32) -> bool {
    ctor(cx, tree, x).is_some_and(|(name, args)| {
        name == "Some" && args.len() == 1 && matches!(tree.exprs[args[0] as usize].e, E::Local(m) if m == l) && local(tree, args[0]) == Some(l)
    })
}

fn nothing(cx: &Cx, tree: &Tree, x: Id) -> bool {
    ctor(cx, tree, x).is_some_and(|(name, args)| name == "None" && args.is_empty())
}

fn manual_ok_err(cx: &mut Cx, tree: &Tree, k: Id) {
    let found = match tree.exprs[k as usize].e {
        E::Match(of, ref arms) if arms.len() == 2 && arms.iter().all(|a| a.1.is_none()) => (0..2).find_map(|i| {
            let (ok, l) = arm_of(cx, tree, arms[i].0)?;
            let other = &arms[1 - i];
            let rest = match tree.pats[other.0 as usize].p {
                P::Wild | P::Bind(_, _, None) => i == 0,
                P::Adt(d, _) => std_name(cx, d) == if ok { "Err" } else { "Ok" },
                _ => false,
            };
            (some_of(cx, tree, arms[i].2, l) && rest && nothing(cx, tree, other.2)).then_some((of, ok))
        }),
        E::If(cond, then, Some(other)) => {
            let E::Let(p, of) = tree.exprs[cond as usize].e else { return };
            arm_of(cx, tree, p).and_then(|(ok, l)| (some_of(cx, tree, then, l) && nothing(cx, tree, other)).then_some((of, ok)))
        }
        _ => None,
    };
    let Some((of, ok)) = found else { return };
    // Not in a `const fn`, which cannot call it.
    let def = cx.def(cx.d);
    if def.kind == K::Fn && def.node != 0 && (1..4).any(|n| cx.text_or(def.ast, cx.ast(def.ast).nodes[def.node as usize].tok.saturating_sub(n)) == "const") {
        return;
    }
    let t = cx.peel(tree.exprs[of as usize].ty);
    if std_adt(cx, t) != "Result" || std_adt(cx, tree.exprs[k as usize].ty) != "Option" {
        return;
    }
    let method = if ok { "ok" } else { "err" };
    let help = format!("help: replace with: `{}.{method}()`", text(cx, tree, of));
    cx.emit(&OK_ERR, at(tree, k), format!("manual implementation of `{method}`"), vec![(NOWHERE, help)]);
}

/// The same condition twice in a chain of `if` and `else if`.
fn same_conditions(cx: &mut Cx, tree: &Tree, k: Id, inner: &mut [bool]) {
    let mut conditions = vec![];
    let mut x = k;
    while let E::If(cond, _, other) = tree.exprs[x as usize].e {
        inner[x as usize] = true;
        conditions.push(cond);
        let Some(other) = other else { break };
        x = peel_block(tree, other);
    }
    for (i, &c) in conditions.iter().enumerate() {
        if !matches!(tree.exprs[c as usize].e, E::Let(..)) && !cx.macro_written(at(tree, c)) && !matches!(tree.exprs[c as usize].e, E::Int(_)) && node_kind(cx, at(tree, c)) != K::MacroCall && pure(cx, tree, c) && conditions[i + 1..].iter().any(|&d| same(cx, tree, c, d)) {
            cx.emit(&SAME_COND, at(tree, c), "these `if` branches have the same condition", vec![]);
            break;
        }
    }
}

fn branches(cx: &mut Cx, tree: &Tree) {
    let mut inner = vec![false; tree.exprs.len()];
    for k in (0..tree.exprs.len() as Id).rev() {
        if cx.macro_written(at(tree, k)) {
            continue;
        }
        manual_ok_err(cx, tree, k);
        if !inner[k as usize] && matches!(tree.exprs[k as usize].e, E::If(..)) {
            same_conditions(cx, tree, k, &mut inner);
        }
    }
}
