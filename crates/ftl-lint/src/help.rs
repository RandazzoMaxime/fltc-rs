//! What many rules ask of a body: where an expression was written, which method it calls, whether two read
//! the same.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, P, Pid, Stmt, Tree};
use ftl_types::ty::{self, Kind, Ty};

use crate::{At, Cx, MethodOf, syntax};

/// Where an expression was written, if no macro wrote it.
pub fn at(cx: &Cx, tree: &Tree, x: Id) -> Option<At> {
    let (a, node) = tree.spans[x as usize];
    (node != 0 && !cx.from_macro(a) && cx.ast(a).tokens.from(cx.ast(a).nodes[node as usize].tok) == 0).then_some((a, node))
}

/// The kind of the node of an expression.
pub fn node_kind(cx: &Cx, tree: &Tree, x: Id) -> K {
    let (a, node) = tree.spans[x as usize];
    cx.ast(a).nodes[node as usize].kind
}

pub fn snippet<'a>(cx: &Cx<'_, 'a>, at: At) -> &'a str {
    syntax::snippet(cx.low.c.r.s, at.0, at.1)
}

/// What a block with nothing but a value stands for.
pub fn peel_block(tree: &Tree, mut x: Id) -> Id {
    while let E::Block(stmts, Some(end)) = &tree.exprs[x as usize].e
        && stmts.is_empty()
    {
        x = *end;
    }
    x
}

pub fn int(tree: &Tree, x: Id) -> Option<u128> {
    match tree.exprs[x as usize].e {
        E::Int(n) if tree.exprs[x as usize].ty != ty::BOOL => Some(n.get()),
        _ => None,
    }
}

pub fn bool_lit(tree: &Tree, x: Id) -> Option<bool> {
    match tree.exprs[x as usize].e {
        E::Int(n) if tree.exprs[x as usize].ty == ty::BOOL => Some(n.get() != 0),
        _ => None,
    }
}

/// A call of a method of the standard library.
pub struct Std<'a, 't> {
    /// The type it is on (`str`, `slice`, `Option`, ..) or its trait.
    pub of: &'a str,
    pub name: &'a str,
    pub def: u32,
    /// With the receiver.
    pub args: &'t [Id],
}

pub fn prim_name(n: u8) -> &'static str {
    ftl_resolve::PRIMITIVES.get(n as usize).copied().unwrap_or("")
}

/// The name of a type of the library or of this program.
pub fn type_name<'a>(cx: &Cx<'_, 'a>, t: Ty) -> &'a str {
    match cx.kind(t) {
        Kind::Slice(_) => "slice",
        Kind::Array(..) => "array",
        Kind::Prim(n) => prim_name(n),
        Kind::Ptr(..) => "ptr",
        _ => cx.adt(t).map_or("", |a| a.0),
    }
}

/// Whether the type is this one of the standard library.
pub fn is_std(cx: &Cx, t: Ty, name: &str) -> bool {
    cx.adt(t).is_some_and(|(n, c)| n == name && matches!(c, "core" | "alloc" | "std"))
}

pub fn std_call<'a, 't>(cx: &mut Cx<'_, 'a>, tree: &'t Tree, x: Id) -> Option<Std<'a, 't>> {
    let E::Call(f, args) = &tree.exprs[x as usize].e else { return None };
    let def = cx.called(tree, *f)?;
    if !matches!(cx.crate_of(def), "core" | "alloc" | "std") {
        return None;
    }
    let of = match cx.method_of(def) {
        Some(MethodOf::Type(t)) => type_name(cx, t),
        Some(MethodOf::Trait(t, _)) => t,
        None => "",
    };
    Some(Std { of, name: cx.name(def), def, args })
}

/// Without the references and `*` that were written or left out.
pub fn peel_refs(tree: &Tree, mut x: Id) -> Id {
    loop {
        match tree.exprs[x as usize].e {
            E::Ref(_, y) | E::Deref(y) | E::OverDeref(y) | E::Coerce(y) => x = y,
            _ => return x,
        }
    }
}

/// Whether two expressions read the same, and reading them changes nothing.
pub fn same(tree: &Tree, x: Id, y: Id) -> bool {
    match (&tree.exprs[x as usize].e, &tree.exprs[y as usize].e) {
        (E::Local(a), E::Local(b)) => a == b,
        (E::Field(a, i), E::Field(b, j)) => i == j && same(tree, *a, *b),
        (E::Index(a, i), E::Index(b, j)) => same(tree, *a, *b) && same(tree, *i, *j),
        (E::Deref(a), E::Deref(b)) | (E::OverDeref(a), E::OverDeref(b)) | (E::Coerce(a), E::Coerce(b)) => same(tree, *a, *b),
        (E::Ref(m, a), E::Ref(n, b)) => m == n && same(tree, *a, *b),
        (E::Int(a), E::Int(b)) => a.get() == b.get(),
        (E::Cast(a), E::Cast(b)) => tree.exprs[x as usize].ty == tree.exprs[y as usize].ty && same(tree, *a, *b),
        (E::Str(a), E::Str(b)) => a == b,
        (E::Const(a, _), E::Const(b, _)) | (E::Static(a), E::Static(b)) => a == b,
        _ => false,
    }
}

/// Calls `f` with the expressions that are directly in `x`; the body of a closure counts.
pub fn parts(cx: &Cx, tree: &Tree, x: Id, f: &mut dyn FnMut(Id)) {
    match &tree.exprs[x as usize].e {
        E::Adt(_, fields, base) => {
            fields.iter().for_each(|x| f(x.1));
            base.iter().for_each(|&y| f(y));
        }
        E::Tuple(l) | E::Array(l) => l.iter().for_each(|&y| f(y)),
        E::Call(g, args) | E::CallTrait(_, g, args) => std::iter::once(g).chain(args.iter()).for_each(|&y| f(y)),
        E::Block(stmts, end) => {
            for s in stmts {
                match s {
                    Stmt::Let(_, v, other) => v.iter().chain(other).for_each(|&y| f(y)),
                    Stmt::Super(_, v) => v.iter().for_each(|&y| f(y)),
                    Stmt::Expr(y) => f(*y),
                }
            }
            end.iter().for_each(|&y| f(y));
        }
        E::Match(y, arms) => {
            f(*y);
            arms.iter().for_each(|a| a.1.iter().chain([&a.2]).for_each(|&y| f(y)));
        }
        E::Index(a, b) | E::OverIndex(a, b) | E::Bin(_, a, b) | E::And(a, b) | E::Or(a, b) | E::Assign(a, b) | E::AssignOp(_, a, b) | E::While(_, a, b) => {
            f(*a);
            f(*b);
        }
        E::If(a, b, c) => {
            f(*a);
            f(*b);
            c.iter().for_each(|&y| f(y));
        }
        E::For(_, _, a, _, b) => {
            f(*a);
            f(*b);
        }
        E::Await(y)
        | E::Repeat(y)
        | E::Field(y, _)
        | E::Deref(y)
        | E::OverDeref(y)
        | E::Ref(_, y)
        | E::Raw(_, y)
        | E::Neg(y)
        | E::Not(y)
        | E::Let(_, y)
        | E::Cast(y)
        | E::Coerce(y)
        | E::Never(y)
        | E::Ahead(y)
        | E::Loop(_, y)
        | E::Labeled(_, y)
        | E::Try(y, ..) => f(*y),
        E::Break(_, y) | E::Return(y) | E::Panic(y) => y.iter().for_each(|&y| f(y)),
        E::Format(format) => format.args.iter().for_each(|&y| f(y)),
        E::Closure(n) => f(cx.low.c.closures[*n as usize].body),
        _ => {}
    }
}

/// Whether `f` holds for `x` or something in it.
pub fn any(cx: &Cx, tree: &Tree, x: Id, f: &mut dyn FnMut(Id) -> bool) -> bool {
    if f(x) {
        return true;
    }
    let mut left = vec![];
    parts(cx, tree, x, &mut |y| left.push(y));
    left.into_iter().any(|y| any(cx, tree, y, f))
}

pub fn uses(cx: &Cx, tree: &Tree, x: Id, local: u32) -> bool {
    any(cx, tree, x, &mut |y| matches!(tree.exprs[y as usize].e, E::Local(l) if l == local))
}

/// The local that a pattern binds by itself, by value and without `mut` being written.
pub fn binding(tree: &Tree, p: Pid) -> Option<u32> {
    match tree.pats[p as usize].p {
        P::Bind(local, _, None) => Some(local),
        _ => None,
    }
}

/// Whether the function `d` has this word before its name (`const`, `unsafe`, `async`).
pub fn qualifier(cx: &Cx, d: u32, word: &str) -> bool {
    let def = cx.def(d);
    if def.node == 0 || def.kind != K::Fn {
        return false;
    }
    let ast = cx.ast(def.ast);
    let t = &ast.tokens;
    // Back over the keywords and the ABI before the name.
    let mut k = ast.nodes[def.node as usize].tok;
    while k > 0 {
        k -= 1;
        match cx.text_or(def.ast, k) {
            "" if t.kind[k as usize] == ftl_syntax::lex::TEXT => {}
            w if w == word => return true,
            "fn" | "unsafe" | "async" | "const" | "extern" | "safe" => {}
            _ => return false,
        }
    }
    false
}

/// What is written of a function before its body.
pub fn signature<'a>(cx: &Cx<'_, 'a>, d: u32) -> &'a str {
    let def = cx.def(d);
    if def.node == 0 || def.kind != K::Fn {
        return "";
    }
    let text = snippet(cx, (def.ast, def.node));
    text.split('{').next().unwrap_or(text)
}

/// Whether an attribute on the definition `d` names `word`.
pub fn has_attr(cx: &Cx, d: u32, word: &str) -> bool {
    let def = cx.def(d);
    let ast = cx.ast(def.ast);
    crate::around(cx, def.ast, def.node).into_iter().any(|list| {
        ast.list(list).iter().any(|&k| {
            let n = ast.nodes[k as usize];
            (n.tok..n.tok + 4).any(|t| cx.text_or(def.ast, t) == word)
        })
    })
}

/// The macro call, as written in the source, that the tree `a` is from.
pub fn macro_call(cx: &Cx, mut a: u32) -> Option<At> {
    let s = cx.low.c.r.s;
    let mut found = None;
    while cx.from_macro(a) {
        let &(b, y) = s.outside.get(&a)?;
        found = Some((b, y));
        a = b;
    }
    found
}

/// A macro call as written, with its arguments: the node only has the path.
pub fn call_text<'a>(cx: &Cx<'_, 'a>, at: At) -> &'a str {
    let s = cx.low.c.r.s;
    let t = &cx.ast(at.0).tokens;
    let first = syntax::first_token(cx.ast(at.0), at.1) as usize;
    let Some(open) = (first..t.kind.len().min(first + 16)).find(|&k| matches!(t.kind[k], b'(' | b'[' | b'{')) else { return "" };
    let close = t.data[open] as usize;
    let end = t.start.get(close).map_or(s.text.len(), |&e| e as usize + 1);
    s.text.get(t.start[first] as usize..end).unwrap_or("").trim_end()
}

/// The call of the macro `name` that the tree `a` is from, through the other macros on the way.
pub fn from_call(cx: &Cx, mut a: u32, name: &str) -> Option<At> {
    for _ in 0..8 {
        let &(b, y) = cx.low.c.r.s.outside.get(&a)?;
        let text = call_text(cx, (b, y));
        let text = ["std::", "core::", "alloc::"].iter().find_map(|p| text.strip_prefix(p)).unwrap_or(text);
        if text.strip_prefix(name).is_some_and(|rest| rest.starts_with('!')) {
            return Some((b, y));
        }
        a = b;
    }
    None
}

/// Whether the `msrv` of the crate, or a `#[clippy::msrv]` around the current definition, is at least this.
pub fn msrv(cx: &Cx, major: u32, minor: u32) -> bool {
    let mut x = cx.d;
    while x != 0 {
        let def = cx.def(x);
        if def.node != 0 {
            let ast = cx.ast(def.ast);
            // `#![clippy::msrv = ".."]` in the body.
            if def.kind == K::Fn
                && let Some((_, inner)) = snippet(cx, (def.ast, def.node)).split_once("#![clippy::msrv")
            {
                let mut parts = inner.split('"').nth(1).unwrap_or("").split('.').map(|n| n.parse::<u32>().unwrap_or(0));
                return (parts.next().unwrap_or(0), parts.next().unwrap_or(0)) >= (major, minor);
            }
            for list in crate::around(cx, def.ast, def.node) {
                for &k in ast.list(list) {
                    let tok = ast.nodes[k as usize].tok;
                    if (tok..tok + 6).any(|t| cx.text_or(def.ast, t) == "msrv") {
                        let text = snippet(cx, (def.ast, k));
                        let mut parts = text.split('"').nth(1).unwrap_or("").split('.').map(|n| n.parse::<u32>().unwrap_or(0));
                        return (parts.next().unwrap_or(0), parts.next().unwrap_or(0)) >= (major, minor);
                    }
                }
            }
        }
        x = cx.parent(x);
    }
    cx.settings.msrv_is(major, minor)
}

/// Whether the current definition is evaluated before the program runs.
pub fn const_context(cx: &Cx) -> bool {
    let kind = cx.def(cx.d).kind;
    matches!(kind, K::Const | K::Static) || qualifier(cx, cx.d, "const")
}
