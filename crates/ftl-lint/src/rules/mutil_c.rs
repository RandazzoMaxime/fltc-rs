//! More of `mutil`.


use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::Ty;

use crate::Cx;
use crate::rules::mutil::*;

/// The inner value if `x` is `Some(a)`, or the closure that wraps its parameter in it (`|y| Some(y)`).
pub fn is_wrapper(cx: &Cx, tree: &Tree, x: Id, name: &str) -> bool {
    if ctor_fn(cx, tree, x) == name {
        return true;
    }
    let Some((pats, body)) = closure(cx, tree, x) else { return false };
    let [p] = pats[..] else { return false };
    let Some(l) = pat_local(tree, p) else { return false };
    matches!(ctor(cx, tree, body), Some((n, ref a)) if n == name && a.len() == 1 && local(tree, a[0]) == Some(l))
}

/// Whether a closure is written without types on its parameters and result.
pub fn untyped(cx: &Cx, tree: &Tree, x: Id) -> bool {
    if text(cx, tree, strip(tree, x)).contains("::<") {
        return false;
    }
    let (a, node) = tree.spans[strip(tree, x) as usize];
    let ast = cx.ast(a);
    let n = ast.nodes[node as usize];
    if n.kind != K::Closure {
        return true;
    }
    let l = ast.list(n.a);
    l[1] == 0 && (l[0] == 0 || ast.list(l[0]).iter().all(|&p| ast.nodes[p as usize].kind != K::Param || ast.nodes[p as usize].b == 0))
}

/// Whether `x` returns early or with `?`.
pub fn jumps(cx: &Cx, tree: &Tree, x: Id) -> bool {
    let mut found = false;
    each(cx, tree, x, &mut |y| found |= matches!(tree.exprs[y as usize].e, E::Return(_) | E::Try(..) | E::Await(_)));
    found
}

/// The text of `a` with the names of the parameters replaced, to compare two closures.
pub fn renamed(cx: &Cx, tree: &Tree, x: Id, name: &str) -> String {
    let t = text(cx, tree, x);
    let mut out = String::new();
    let mut word = String::new();
    let word_char = |c: char| c == '_' || c.is_alphanumeric();
    for c in t.chars().chain(std::iter::once('\0')) {
        if word_char(c) {
            word.push(c);
            continue;
        }
        out.push_str(if word == name { "\u{1}" } else { &word });
        word.clear();
        if c != '\0' {
            out.push(c);
        }
    }
    out
}

/// The name of the only parameter of a closure.
pub fn param_name<'a>(cx: &Cx<'_, 'a>, tree: &Tree, x: Id) -> Option<&'a str> {
    let (a, node) = tree.spans[strip(tree, x) as usize];
    let ast = cx.ast(a);
    let n = ast.nodes[node as usize];
    if n.kind != K::Closure || ast.list(n.a)[0] == 0 {
        return None;
    }
    let &[p] = ast.list(ast.list(n.a)[0]) else { return None };
    let pat = if ast.nodes[p as usize].kind == K::Param { ast.nodes[p as usize].a } else { p };
    let pat = ast.nodes[pat as usize];
    Some(cx.text(a, pat.tok))
}

/// A trait of the standard library by the end of its path, as `["core", "fmt", "Debug"]`.
pub fn std_item(cx: &mut Cx, path: &[&str]) -> Option<u32> {
    thread_local!(static FOUND: std::cell::RefCell<std::collections::HashMap<(usize, String), Option<u32>>> = Default::default());
    let key = (cx.low.c.r.defs.len(), path.join("::"));
    if let Some(d) = FOUND.with(|f| f.borrow().get(&key).copied()) {
        return d;
    }
    let [krate, .., module, name] = *path else { return None };
    let found = (1..cx.low.c.r.defs.len() as u32)
        .find(|&d| cx.def(d).kind == K::Trait && cx.name(d) == name && cx.crate_of(d) == krate && cx.name(cx.def(d).parent) == module);
    FOUND.with(|f| f.borrow_mut().insert(key, found));
    found
}

pub fn implements(cx: &mut Cx, t: Ty, path: &[&str]) -> bool {
    std_item(cx, path).is_some_and(|d| cx.low.holds(d, t))
}

/// The value that a local is bound to once, or `x` itself: `expr_or_init` of clippy.
pub fn or_init(cx: &Cx, tree: &Tree, x: Id) -> Id {
    let Some(l) = local(tree, x) else { return x };
    use ftl_types::tree::Stmt;
    for e in &tree.exprs {
        let E::Block(ref stmts, _) = e.e else { continue };
        for s in stmts {
            if let Stmt::Let(p, Some(v), None) = *s
                && pat_local(tree, p) == Some(l)
            {
                let (a, node) = tree.pat_spans[p as usize];
                let tok = cx.ast(a).nodes[node as usize].tok;
                let mutable = crate::syntax::snippet(cx.low.c.r.s, a, node).starts_with("mut ") || cx.text_or(a, tok.saturating_sub(1)) == "mut";
                return if mutable { x } else { or_init(cx, tree, v) };
            }
        }
    }
    x
}

pub static RULES: &[crate::Rule] = &[];
