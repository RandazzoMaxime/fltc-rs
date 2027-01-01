//! Values of `()` that are compared or passed on, empty `if`s, and `let x = ..; x`.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::{Kind, Ty};

use super::bcommon::{between, body_nodes, node, span, upward};
use crate::{Cx, Group, Lint, Pass, Rule, lint};

static UNIT_CMP: Lint = lint("clippy::unit_cmp", Group::Correctness);
static UNIT_ARG: Lint = lint("clippy::unit_arg", Group::Complexity);
static IFS: Lint = lint("clippy::needless_ifs", Group::Complexity);
static LET_RETURN: Lint = lint("clippy::let_and_return", Group::Style);

pub static RULES: &[Rule] = &[
    Rule { lints: &[&UNIT_CMP, &UNIT_ARG], pass: Pass::Body(units) },
    Rule { lints: &[&IFS], pass: Pass::Item(empty_ifs) },
    Rule { lints: &[&LET_RETURN], pass: Pass::Body(let_and_return) },
];

fn unit(cx: &Cx, t: Ty) -> bool {
    matches!(cx.kind(t), Kind::Tuple(l) if cx.low.c.t.get(l).is_empty())
}

fn units(cx: &mut Cx, tree: &Tree) {
    let mut seen = std::collections::HashSet::new();
    for (k, x) in tree.exprs.iter().enumerate() {
        compared(cx, tree, k as Id);
        match &x.e {
            E::Call(_, args) | E::CallTrait(_, _, args) => arguments(cx, tree, k as Id, args, &mut seen),
            E::Adt(_, fields, None) => {
                let args: Vec<Id> = fields.iter().map(|f| f.1).collect();
                arguments(cx, tree, k as Id, &args, &mut seen);
            }
            _ => {}
        }
    }
}

/// Comparisons of `()` are calls of `PartialEq` or `PartialOrd`.
fn compared(cx: &mut Cx, tree: &Tree, k: Id) {
    let n = node(cx, tree, k).1;
    let (sign, result) = match n.kind {
        K::Eq => ("==", "true"),
        K::Le => ("<=", "true"),
        K::Ge => (">=", "true"),
        K::Ne => ("!=", "false"),
        K::Lt => ("<", "false"),
        K::Gt => (">", "false"),
        _ => return,
    };
    let left = match &tree.exprs[k as usize].e {
        E::Bin(_, l, _) => *l,
        E::Call(_, args) if args.len() == 2 => args[0],
        _ => return,
    };
    let mut t = tree.exprs[left as usize].ty;
    if let Kind::Ref(_, u) = cx.kind(t) {
        t = u;
    }
    let at = tree.spans[k as usize];
    if unit(cx, t) && !cx.from_macro(at.0) && cx.ast(at.0).tokens.from(n.tok) == 0 {
        cx.emit(&UNIT_CMP, at, format!("{sign}-comparison of unit values detected. This will always be {result}"), vec![]);
    }
}

fn arguments(cx: &mut Cx, tree: &Tree, k: Id, args: &[Id], seen: &mut std::collections::HashSet<(u32, u32)>) {
    let at = tree.spans[k as usize];
    let n = node(cx, tree, k).1;
    if !matches!(n.kind, K::Call | K::Method) || cx.from_macro(at.0) || cx.ast(at.0).tokens.from(n.tok) != 0 {
        return;
    }
    let written = args
        .iter()
        .filter(|&&arg| {
            let x = &tree.exprs[arg as usize];
            let v = node(cx, tree, arg).1;
            let a = tree.spans[arg as usize].0;
            unit(cx, x.ty)
                && !matches!(x.e, E::Never(_) | E::Try(..) | E::Return(_) | E::Break(..) | E::Continue(_))
                && !matches!(v.kind, K::Path | K::Try)
                && !(v.kind == K::TupleExpr && cx.ast(a).list(v.a).is_empty())
                && tree.spans[arg as usize] != at
        })
        .count();
    if written > 0 && seen.insert(at) {
        let (one, s) = if written > 1 { ("", "s") } else { ("a ", "") };
        cx.emit(&UNIT_ARG, at, format!("passing {one}unit value{s} to a function"), vec![]);
    }
}

/// `if c {}` as a statement.
fn empty_ifs(cx: &mut Cx) {
    let Some((a, nodes)) = body_nodes(cx) else { return };
    let ast = cx.ast(a);
    let def = cx.def(cx.d);
    let up = upward(cx, a, cx.parts(cx.d)[if def.kind == K::Fn { 4 } else if def.kind == K::Const { 3 } else { 2 }]);
    for x in nodes {
        let n = ast.nodes[x as usize];
        if n.kind != K::If || ast.tokens.from(n.tok) != 0 {
            continue;
        }
        let &[cond, then, other] = ast.list(n.a) else { continue };
        // Nor `if let`, also not in a chain.
        let mut lets = false;
        crate::syntax::walk(ast, cond, &mut |y| {
            lets |= ast.nodes[y as usize].kind == K::LetCond;
            ast.nodes[y as usize].kind != K::Block
        });
        if lets || other != 0 || ast.nodes[then as usize].kind != K::Block || !ast.list(ast.nodes[then as usize].a).is_empty() {
            continue;
        }
        let (first, last) = span(cx, a, then);
        if between(cx, a, first, last).chars().any(|c| !c.is_whitespace() && c != '{') {
            continue;
        }
        let Some(&p) = up.get(&x) else { continue };
        let parent = ast.nodes[p as usize];
        // With `;`, or as the value of the block, clippy says nothing.
        let statement = parent.kind == K::Block && ast.list(parent.a).last() != Some(&x);
        if statement {
            cx.emit(&IFS, (a, x), "this `if` branch is empty", vec![]);
        }
    }
}

/// Whether a value of the type may borrow from what made it.
fn borrows(cx: &Cx, t: Ty, depth: u32) -> bool {
    match cx.kind(t) {
        Kind::Ref(..) | Kind::Dyn(..) => true,
        Kind::Adt(d, args) => {
            let lifetimes = {
                let def = cx.def(d);
                let ast = cx.ast(def.ast);
                let generics = cx.parts(d)[1];
                generics != 0 && ast.list(ast.nodes[generics as usize].a).iter().any(|&p| ast.nodes[p as usize].kind == K::LifetimeParam)
            };
            lifetimes || depth > 4 || cx.low.c.t.get(args).iter().any(|&u| borrows(cx, u, depth + 1))
        }
        Kind::Tuple(l) => depth > 4 || cx.low.c.t.get(l).iter().any(|&u| borrows(cx, u, depth + 1)),
        Kind::Prim(_) => false,
        _ => true,
    }
}

fn let_and_return(cx: &mut Cx, tree: &Tree) {
    let Some((a, nodes)) = body_nodes(cx) else { return };
    let ast = cx.ast(a);
    let edition = cx.low.c.r.s.crates[cx.krate() as usize].unit.edition;
    for x in nodes {
        let n = ast.nodes[x as usize];
        if n.kind != K::Block || ast.tokens.from(n.tok) != 0 {
            continue;
        }
        let list = ast.list(n.a);
        let [.., stmt, tail] = list else { continue };
        let (stmt, tail) = (*stmt, *tail);
        let (s, t) = (ast.nodes[stmt as usize], ast.nodes[tail as usize]);
        if s.kind != K::Let || t.kind != K::Path || ast.tokens.from(s.tok) != 0 || ast.tokens.from(t.tok) != 0 {
            continue;
        }
        let &[pat, ty, value, other] = ast.list(s.a) else { continue };
        if ty != 0 || other != 0 || value == 0 || ast.nodes[pat as usize].kind != K::Bind || ast.nodes[pat as usize].a != 0 {
            continue;
        }
        let name = cx.text_or(a, ast.nodes[pat as usize].tok);
        let (first, last) = span(cx, a, tail);
        if first != last || name.is_empty() || cx.text_or(a, first as u32) != name {
            continue;
        }
        // Only `;` and space in between: a comment or a `cfg` says that the `let` is wanted.
        let end = span(cx, a, stmt).1;
        let end = if ast.tokens.kind.get(end + 1) == Some(&b';') { end + 1 } else { end };
        if !between(cx, a, end, first).trim_start_matches(|c: char| c != ';' && !c.is_whitespace() && c != '/').trim().trim_matches(';').trim().is_empty() {
            continue;
        }
        // Before 2024, temporaries of the last expression live longer than the locals of the block.
        if edition < 2024 {
            let mut inside = std::collections::HashSet::new();
            crate::syntax::walk(ast, value, &mut |y| inside.insert(y));
            let lends = (0..tree.exprs.len()).any(|k| {
                tree.spans[k].0 == a && inside.contains(&tree.spans[k].1) && matches!(tree.exprs[k].e, E::Call(..) | E::CallTrait(..)) && borrows(cx, tree.exprs[k].ty, 0)
            });
            if lends {
                continue;
            }
        }
        cx.emit(&LET_RETURN, (a, tail), "returning the result of a `let` binding from a block", vec![]);
    }
}
