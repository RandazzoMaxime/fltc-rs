//! References that a generic parameter or a format string does not need.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Show, Tree};
use ftl_types::ty::{Kind, Ty};

use super::bcommon::{node, tokens};
use crate::{Cx, Group, Lint, Pass, Rule, lint, parents, syntax};

static GENERIC: Lint = lint("clippy::needless_borrows_for_generic_args", Group::Style);
static FORMAT: Lint = lint("clippy::useless_borrows_in_formatting", Group::Perf);

pub static RULES: &[Rule] = &[
    Rule { lints: &[&GENERIC], pass: Pass::Body(generic_args) },
    Rule { lints: &[&FORMAT], pass: Pass::Body(formatting) },
];

/// Where the argument was written as `&x`, also among the arguments of a macro: the node of `x`.
fn borrowed(cx: &Cx, tree: &Tree, x: Id) -> Option<(u32, u32, u32)> {
    let (a, n) = tree.spans[x as usize];
    let ast = cx.ast(a);
    let node = ast.nodes[n as usize];
    (matches!(node.kind, K::Ref | K::RefMut) && (!cx.from_macro(a) || ast.tokens.from(node.tok) == 0)).then_some((a, n, node.a))
}

/// `format!("{}", &x)`
fn formatting(cx: &mut Cx, tree: &Tree) {
    for x in &tree.exprs {
        let E::Format(ref f) = x.e else { continue };
        for &(k, show) in &f.uses {
            if !matches!(show, Show::Display | Show::Debug) {
                continue;
            }
            let Some(&arg) = f.args.get(k as usize) else { continue };
            let Some((a, n, _)) = borrowed(cx, tree, arg) else { continue };
            // Without the reference the value has to be `Sized`.
            let Kind::Ref(_, t) = cx.kind(tree.exprs[arg as usize].ty) else { continue };
            if matches!(cx.kind(t), Kind::Slice(_) | Kind::Dyn(..) | Kind::Param(..)) || matches!(cx.kind(t), Kind::Prim(p) if ftl_resolve::PRIMITIVES[p as usize] == "str") {
                continue;
            }
            // The macro that was called, through those that it is written with.
            let mut at = a;
            let mut name = "format";
            while let Some(&(b, y)) = cx.low.c.r.s.outside.get(&at) {
                let call = cx.ast(b).nodes[y as usize];
                if call.kind != K::MacroCall {
                    break;
                }
                name = tokens(cx, b, call.a).iter().rev().find(|t| !t.1.is_empty()).map_or(name, |t| t.1);
                at = b;
            }
            // Only the macros of the library, and not those that a macro of one's own wrote.
            let library = ["format", "print", "println", "eprint", "eprintln", "write", "writeln", "panic", "assert", "assert_eq", "assert_ne", "debug_assert", "debug_assert_eq", "debug_assert_ne", "format_args", "unreachable", "todo"];
            if !library.contains(&name) {
                continue;
            }
            cx.emit(&FORMAT, (a, n), format!("redundant reference in `{name}!` argument"), vec![]);
        }
    }
}

/// Whether the parameter is the type of one parameter only, and of nothing that comes back.
fn mentions(cx: &Cx, t: Ty, param: Ty, depth: u32) -> bool {
    if t == param || depth > 6 {
        return true;
    }
    let list = match cx.kind(t) {
        Kind::Adt(_, l) | Kind::Tuple(l) => cx.low.c.t.get(l).to_vec(),
        Kind::Ref(_, u) | Kind::Ptr(_, u) | Kind::Slice(u) => vec![u],
        _ => return false,
    };
    list.into_iter().any(|u| mentions(cx, u, param, depth + 1))
}

/// The names of the bounds that are written for the type of the parameter `i` of `d`.
fn bounds<'a>(cx: &Cx<'_, 'a>, d: u32, i: usize) -> Option<Vec<&'a str>> {
    let def = cx.def(d);
    let a = def.ast;
    let ast = cx.ast(a);
    let parts = cx.parts(d);
    let list = |l: u32| if l == 0 { &[][..] } else { ast.list(l) };
    let param = ast.nodes[*list(parts[2]).get(i)? as usize];
    if param.kind != K::Param || param.b == 0 {
        return None;
    }
    let ty = ast.nodes[param.b as usize];
    let mut out = vec![];
    let mut add = |b: u32| {
        // The last name before the arguments.
        let mut last = "";
        for t in tokens(cx, a, b) {
            if matches!(t.0, b'<' | b'(') {
                break;
            }
            if !t.1.is_empty() {
                last = t.1;
            }
        }
        out.push(last);
    };
    if ty.kind == K::ImplTrait {
        list(ty.a).iter().for_each(|&b| add(b));
        return Some(out);
    }
    let name = tokens(cx, a, param.b);
    let [(_, name)] = name[..] else { return None };
    let generics = parts[1];
    if generics == 0 {
        return None;
    }
    let generics = ast.nodes[generics as usize];
    for &p in list(generics.a) {
        let n = ast.nodes[p as usize];
        if n.kind == K::TypeParam && cx.text_or(a, n.tok) == name {
            list(n.a).iter().for_each(|&b| add(b));
        }
    }
    for &w in list(generics.b) {
        let n = ast.nodes[w as usize];
        if n.kind == K::Where && n.a != 0 && matches!(tokens(cx, a, n.a)[..], [(_, t)] if t == name) {
            list(n.b).iter().for_each(|&b| add(b));
        }
    }
    Some(out)
}

/// Whether the local is a closure that is `Copy`: it takes nothing by value or to change it.
fn copy_closure(cx: &Cx, tree: &Tree, local: Id) -> bool {
    let E::Local(l) = tree.exprs[local as usize].e else { return false };
    let bound = tree.exprs.iter().find_map(|x| match x.e {
        E::Block(ref stmts, _) => stmts.iter().find_map(|s| match *s {
            ftl_types::tree::Stmt::Let(p, Some(v), None) if matches!(tree.pats[p as usize].p, ftl_types::tree::P::Bind(b, ..) if b == l) => Some(v),
            _ => None,
        }),
        _ => None,
    });
    let Some(E::Closure(n)) = bound.map(|v| &tree.exprs[v as usize].e) else { return false };
    let closure = &cx.low.c.closures[*n as usize];
    if closure.is_move {
        return false;
    }
    let (a, node) = tree.spans[bound.unwrap() as usize];
    let ast = cx.ast(a);
    let mut inside = std::collections::HashSet::new();
    syntax::walk(ast, node, &mut |y| inside.insert(y));
    let up = parents(tree);
    (0..tree.exprs.len()).all(|k| {
        if tree.spans[k].0 != a || !inside.contains(&tree.spans[k].1) {
            return true;
        }
        match tree.exprs[k].e {
            E::Ref(true, _) | E::Assign(..) | E::AssignOp(..) | E::Raw(..) => false,
            // Used by value, which only what is copied allows.
            E::Local(_) => {
                let p = up[k];
                p != Id::MAX && matches!(tree.exprs[p as usize].e, E::Ref(false, _)) || matches!(cx.kind(tree.exprs[k].ty), Kind::Prim(_) | Kind::Ref(false, _))
            }
            _ => true,
        }
    })
}

/// `f(&x)` where `f` takes any `impl AsRef<..>` or `Fn`.
fn generic_args(cx: &mut Cx, tree: &Tree) {
    for (k, x) in tree.exprs.iter().enumerate() {
        let E::Call(f, ref args) = x.e else { continue };
        let a = tree.spans[k].0;
        let kind = node(cx, tree, k as Id).1.kind;
        if cx.from_macro(a) || !matches!(kind, K::Call | K::Method) {
            continue;
        }
        let Some(d) = cx.called(tree, f) else { continue };
        if cx.def(d).kind != K::Fn {
            continue;
        }
        for (i, &arg) in args.iter().enumerate() {
            // The receiver is no such argument.
            if i == 0 && kind == K::Method {
                continue;
            }
            let E::Ref(false, value) = tree.exprs[arg as usize].e else { continue };
            let Some((b, whole, _)) = borrowed(cx, tree, arg) else { continue };
            if cx.def(d).krate != cx.krate() && cx.low.c.r.ast(cx.def(d).ast).nodes.is_empty() {
                continue;
            }
            let sig = cx.low.c.sig(d);
            let Some(&param) = sig.params.get(i) else { continue };
            if !matches!(cx.kind(param), Kind::Param(..))
                || mentions(cx, sig.ret, param, 0)
                || sig.params.iter().enumerate().any(|(j, &p)| j != i && mentions(cx, p, param, 0))
            {
                continue;
            }
            let Some(names) = bounds(cx, d, i) else { continue };
            let names: Vec<&str> = names.into_iter().filter(|n| !matches!(*n, "Sized" | "Send" | "Sync")).collect();
            if names.is_empty() {
                continue;
            }
            let ty = tree.exprs[value as usize].ty;
            let holds = if names.iter().all(|n| *n == "AsRef") {
                // Only what a call just made, so that nobody else needs it.
                matches!(tree.exprs[value as usize].e, E::Call(..))
                    && (matches!(cx.kind(ty), Kind::Array(..)) || matches!(cx.adt(ty), Some(("Vec" | "String", "alloc"))))
            } else if names.iter().all(|n| matches!(*n, "Fn" | "FnMut" | "FnOnce")) {
                copy_closure(cx, tree, value)
            } else {
                false
            };
            if holds {
                cx.emit(&GENERIC, (b, whole), "the borrowed expression implements the required traits", vec![]);
            }
        }
    }
}
