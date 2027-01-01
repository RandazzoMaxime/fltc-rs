//! `redundant_closure` and `redundant_closure_for_method_calls`: a closure that only passes its parameters on.

use std::collections::HashSet;

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::Kind;

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, help, lint, syntax};

static REDUNDANT: Lint = lint("clippy::redundant_closure", Group::Style);
static FOR_METHODS: Lint = lint("clippy::redundant_closure_for_method_calls", Group::Pedantic);

pub static RULES: &[Rule] = &[Rule { lints: &[&REDUNDANT, &FOR_METHODS], pass: Pass::Body(closures) }];

/// The arguments of the calls, in the syntax, and whether it is a method call.
fn arguments(cx: &Cx) -> std::collections::HashMap<(u32, u32), bool> {
    let def = cx.def(cx.d);
    let mut out = std::collections::HashMap::new();
    let ast = cx.ast(def.ast);
    if def.node == 0 {
        return out;
    }
    let bare = |mut x: u32| {
        while ast.nodes[x as usize].kind == K::Paren {
            x = ast.nodes[x as usize].a;
        }
        x
    };
    syntax::walk(ast, def.node, &mut |x| {
        let n = ast.nodes[x as usize];
        match n.kind {
            K::Call => {
                out.insert((def.ast, bare(n.a)), false);
                ast.list_or_empty(n.b).iter().for_each(|&y| _ = out.insert((def.ast, bare(y)), false));
            }
            K::Method => {
                if let [_, args] = ast.list_or_empty(n.b)[..] {
                    ast.list_or_empty(args).iter().for_each(|&y| _ = out.insert((def.ast, bare(y)), true));
                }
            }
            _ => {}
        }
        true
    });
    out
}

trait ListOrEmpty {
    fn list_or_empty(&self, at: u32) -> &[u32];
}
impl ListOrEmpty for ftl_syntax::Ast {
    fn list_or_empty(&self, at: u32) -> &[u32] {
        if at == 0 { &[] } else { self.list(at) }
    }
}

/// Whether `x` reads the local `l` as it is, or borrows again what it refers to.
fn is_param(tree: &Tree, x: Id, l: u32) -> bool {
    match tree.exprs[x as usize].e {
        E::Local(m) => m == l,
        E::Ref(_, y) => match tree.exprs[y as usize].e {
            E::Deref(z) => matches!(tree.exprs[z as usize].e, E::Local(m) if m == l) && tree.exprs[z as usize].ty == tree.exprs[x as usize].ty,
            _ => false,
        },
        _ => false,
    }
}

fn closures(cx: &mut Cx, tree: &Tree) {
    let mut args = None;
    let mut seen = HashSet::new();
    let mut up = None;
    for k in 0..tree.exprs.len() {
        let E::Closure(n) = tree.exprs[k].e else { continue };
        let Some(at) = help::at(cx, tree, k as Id) else { continue };
        let ast = cx.ast(at.0);
        let node = ast.nodes[at.1 as usize];
        if node.kind != K::Closure || !seen.insert(at) || cx.from_macro(cx.def(cx.d).ast) {
            continue;
        }
        let Some(&of_method) = args.get_or_insert_with(|| arguments(cx)).get(&at) else { continue };
        let parts = ast.list(node.a);
        let params = ast.list_or_empty(parts[0]);
        // Written types of parameters or of the result may matter.
        if parts[1] != 0 || params.iter().any(|&p| ast.nodes[p as usize].kind == K::Param && ast.nodes[p as usize].b != 0) {
            continue;
        }
        let closure = &cx.low.c.closures[n as usize];
        let (body, pats) = (closure.body, closure.pats.clone());
        let (a, node_of_body) = tree.spans[body as usize];
        if cx.from_macro(a) {
            let empty = help::macro_call(cx, a).is_some_and(|c| help::call_text(cx, c).replace(' ', "") == "vec![]");
            if empty && pats.is_empty() {
                cx.emit(&REDUNDANT, at, "redundant closure", vec![(NOWHERE, "help: replace the closure with `Vec::new`".into())]);
            }
            continue;
        }
        let locals: Option<Vec<u32>> = pats.iter().map(|&p| help::binding(tree, p)).collect();
        let Some(locals) = locals else { continue };
        if (0..params.len()).any(|i| help::snippet(cx, (at.0, params[i])).contains(char::is_whitespace)) {
            continue;
        }
        let shape = cx.ast(a).nodes[node_of_body as usize].kind;
        let (callee, call_args) = match &tree.exprs[body as usize].e {
            E::Call(f, list) | E::CallTrait(_, f, list) => (*f, list),
            _ => continue,
        };
        if !matches!(shape, K::Call | K::Method) || call_args.len() != locals.len() || !call_args.iter().zip(&locals).all(|(&x, &l)| is_param(tree, x, l)) {
            continue;
        }
        if shape == K::Method {
            let Some(d) = cx.called(tree, callee) else { continue };
            // A trait with parameters may want another of its implementations.
            let parent = cx.def(d).parent;
            let generic = cx.def(parent).kind == K::Trait && help::snippet(cx, (cx.def(parent).ast, cx.def(parent).node)).split('{').next().unwrap_or("").contains('<');
            if help::has_attr(cx, d, "track_caller") || help::qualifier(cx, d, "unsafe") || generic {
                continue;
            }
            cx.emit(&FOR_METHODS, at, "redundant closure", vec![(NOWHERE, "help: replace the closure with the method itself".into())]);
            continue;
        }
        let path = help::peel_refs(tree, callee);
        if help::node_kind(cx, tree, path) != K::Path {
            continue;
        }
        let what = match (&tree.exprs[path as usize].e, cx.kind(tree.exprs[path as usize].ty)) {
            (E::Fn, Kind::FnDef(d, list)) => {
                let generic = cx.low.c.t.get(list).to_vec();
                if help::has_attr(cx, d, "track_caller") || help::qualifier(cx, d, "unsafe") || generic.iter().any(|&t| matches!(cx.kind(t), Kind::Param(..))) {
                    continue;
                }
                if of_method && help::signature(cx, d).rsplit("->").next().is_some_and(|r| r.contains("'static")) && receiver_is_call(cx, at) {
                    continue;
                }
                if higher_ranked(cx, tree, &mut up, k as Id) && !late_bound(cx, tree, d, &locals) {
                    continue;
                }
                match cx.def(d).kind {
                    K::Fn if matches!(cx.def(cx.def(d).parent).kind, K::Impl | K::Trait) => "associated function",
                    K::Fn => "function",
                    K::Variant => "tuple variant",
                    _ => "tuple struct",
                }
            }
            (E::Local(l), _) => {
                let t = cx.peel(tree.exprs[path as usize].ty);
                // A generic or boxed function does not take references of any lifetime by being passed on.
                let referred = locals.iter().any(|&p| tree.locals.iter().any(|x| x.0 == p && matches!(cx.kind(x.1), Kind::Ref(..))));
                if referred || locals.contains(l) || cx.adt(t).is_some_and(|a| matches!(a.0, "Rc" | "Arc")) || help::signature(cx, cx.d).contains("AsyncFn") {
                    continue;
                }
                "function"
            }
            _ => continue,
        };
        cx.emit(&REDUNDANT, at, "redundant closure", vec![(NOWHERE, format!("help: replace the closure with the {what} itself"))]);
    }
}

fn receiver_is_call(cx: &Cx, closure: (u32, u32)) -> bool {
    let ast = cx.ast(closure.0);
    ast.nodes.iter().any(|n| {
        n.kind == K::Method
            && matches!(ast.nodes[n.a as usize].kind, K::Call | K::Method)
            && matches!(ast.list_or_empty(n.b), [_, args] if ast.list_or_empty(*args).contains(&closure.1))
    })
}

/// Whether what takes the closure asks it to take references of any lifetime: a bound `Fn(&..)`.
fn higher_ranked(cx: &mut Cx, tree: &Tree, up: &mut Option<Vec<Id>>, closure: Id) -> bool {
    let call = up.get_or_insert_with(|| crate::parents(tree))[closure as usize];
    let Some(E::Call(f, _)) = tree.exprs.get(call as usize).map(|x| &x.e) else { return false };
    let Some(outer) = cx.called(tree, *f) else { return false };
    let text = help::signature(cx, outer);
    ["Fn(", "FnMut(", "FnOnce("].iter().any(|bound| text.split(bound).skip(1).any(|rest| rest.split(')').next().is_some_and(|p| p.contains('&'))))
}

/// Whether the function takes each reference for any lifetime, too.
fn late_bound(cx: &mut Cx, tree: &Tree, d: u32, locals: &[u32]) -> bool {
    let referred: Vec<usize> = (0..locals.len())
        .filter(|&i| tree.locals.iter().any(|l| l.0 == locals[i] && matches!(cx.kind(l.1), Kind::Ref(..))))
        .collect();
    if referred.is_empty() {
        return true;
    }
    if cx.def(d).kind != K::Fn {
        return false;
    }
    let parent = cx.def(cx.def(d).parent);
    if parent.kind == K::Impl && help::snippet(cx, (parent.ast, parent.node)).split('{').next().is_some_and(|h| h.contains('\'')) {
        return false;
    }
    let sig = cx.low.c.sig(d);
    let text = help::signature(cx, d);
    !text.contains('\'') && referred.iter().all(|&i| sig.params.get(i).is_some_and(|&t| matches!(cx.kind(t), Kind::Ref(..))))
}
