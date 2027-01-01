//! What the rules about method calls share: the call, its receiver without the steps that are added to it, and
//! questions about types and expressions.

use ftl_expand::BY_TOKEN;
use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::{Kind, Ty};

use crate::{Cx, MethodOf, syntax};
pub use crate::rules::mutil_b::*;
pub use crate::rules::mutil_c::*;

pub static RULES: &[crate::Rule] = &[];

/// A call that is written `receiver.name(..)` of a function that is found.
pub struct Mcall<'a> {
    pub k: Id,
    pub d: u32,
    pub name: &'a str,
    /// The type of an inherent method (`Option`, `slice`, `str`, `Vec`, ..) or the trait of one (`Iterator`).
    pub of: &'a str,
    /// Whether it is of the standard library.
    pub std: bool,
    /// The receiver without the references and dereferences that are not written.
    pub recv: Id,
    /// The receiver as it is passed.
    pub recv_raw: Id,
    /// The arguments without the receiver.
    pub args: Vec<Id>,
    /// Tree and node of the whole call, and of its name.
    pub at: (u32, u32),
    pub name_at: (u32, u32),
}

impl Mcall<'_> {
    pub fn is(&self, of: &str, name: &str) -> bool {
        self.std && self.of == of && self.name == name
    }
    /// A method of one of these, which have it in the standard library.
    pub fn is_of(&self, of: &[&str]) -> bool {
        self.std && of.contains(&self.of)
    }
}

pub fn node_kind(cx: &Cx, at: (u32, u32)) -> K {
    cx.ast(at.0).nodes[at.1 as usize].kind
}

/// The expression without what the language adds to it: references, dereferences and coercions of the receiver.
pub fn strip(tree: &Tree, mut x: Id) -> Id {
    loop {
        let inner = match tree.exprs[x as usize].e {
            E::Ref(_, y) | E::Raw(_, y) | E::Deref(y) | E::OverDeref(y) | E::Coerce(y) | E::Never(y) => y,
            _ => return x,
        };
        if tree.spans[inner as usize] != tree.spans[x as usize] {
            return x;
        }
        x = inner;
    }
}

/// The call at `k` as a method call, whatever wrote the receiver and the arguments.
pub fn mcall_any<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, k: Id) -> Option<Mcall<'a>> {
    let E::Call(f, ref args) = tree.exprs[k as usize].e else { return None };
    let at = tree.spans[k as usize];
    if args.is_empty() || macro_written(cx, at) || node_kind(cx, at) != K::Method {
        return None;
    }
    let d = cx.called(tree, f)?;
    let std = matches!(cx.crate_of(d), "core" | "alloc" | "std");
    let of = match cx.method_of(d)? {
        MethodOf::Trait(of, _) => of,
        MethodOf::Type(this) => kind_name(cx, this),
    };
    Some(Mcall {
        k,
        d,
        name: cx.name(d),
        of,
        std,
        recv: strip(tree, args[0]),
        recv_raw: args[0],
        args: args[1..].to_vec(),
        at,
        name_at: (at.0, at.1 | BY_TOKEN),
    })
}

/// The same, unless a macro wrote the receiver or an argument.
pub fn mcall<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, k: Id) -> Option<Mcall<'a>> {
    let m = mcall_any(cx, tree, k)?;
    let written = !in_macro(cx, tree, m.recv) && m.args.iter().all(|&a| !in_macro(cx, tree, a));
    written.then_some(m)
}

/// Where the token before the name of a method ends, which is where a span from `.name` on starts in clippy.
pub fn after_receiver(cx: &Cx, name: (u32, u32)) -> (u32, u32) {
    let (a, x) = (name.0, name.1 & !BY_TOKEN);
    let ast = cx.ast(a);
    let tok = ast.nodes[x as usize].tok - 2;
    let t = &ast.tokens;
    let len = match t.kind[tok as usize] {
        ftl_syntax::lex::IDENT => cx.text(a, tok).len() as u32,
        _ => 1,
    };
    (u32::MAX, cx.low.c.r.s.token_at(a, tok) + len)
}

/// The method call that the receiver of `m` is, as `a.b()` in `a.b().c()`.
pub fn inner<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, m: &Mcall<'a>) -> Option<Mcall<'a>> {
    mcall(cx, tree, m.recv)
}

/// The function that `x` calls by a path, as `Some(a)` or `Vec::new()`, with its arguments.
pub fn path_call<'t>(cx: &Cx, tree: &'t Tree, x: Id) -> Option<(u32, &'t [Id])> {
    let E::Call(f, ref args) = tree.exprs[x as usize].e else { return None };
    Some((cx.called(tree, f)?, args))
}

/// The name of a definition of the standard library, or nothing.
pub fn std_name<'a>(cx: &Cx<'_, 'a>, d: u32) -> &'a str {
    if matches!(cx.crate_of(d), "core" | "alloc" | "std") { cx.name(d) } else { "" }
}

pub fn in_macro(cx: &Cx, tree: &Tree, x: Id) -> bool {
    macro_written(cx, tree.spans[x as usize])
}

pub fn macro_written(cx: &Cx, at: (u32, u32)) -> bool {
    cx.macro_written(at)
}

/// The text of an expression, `..` if a macro wrote it in another place.
pub fn text<'a>(cx: &Cx<'_, 'a>, tree: &Tree, x: Id) -> &'a str {
    let (a, node) = tree.spans[x as usize];
    if macro_written(cx, (a, node)) {
        return "..";
    }
    syntax::snippet(cx.low.c.r.s, a, node)
}

pub fn ty(tree: &Tree, x: Id) -> Ty {
    tree.exprs[x as usize].ty
}

/// The name of a type, of a slice and so on: `Option`, `Vec`, `str`, `slice`, `array`, `i32`.
pub fn kind_name<'a>(cx: &Cx<'_, 'a>, t: Ty) -> &'a str {
    match cx.kind(t) {
        Kind::Slice(_) => "slice",
        Kind::Array(..) => "array",
        Kind::Prim(p) => ftl_resolve::PRIMITIVES[p as usize],
        _ => cx.adt(t).map_or("", |a| a.0),
    }
}

/// The type behind all references.
pub fn peeled<'a>(cx: &Cx<'_, 'a>, t: Ty) -> &'a str {
    let t = cx.peel(t);
    kind_name(cx, t)
}

/// The name of a type of the standard library.
pub fn std_adt<'a>(cx: &Cx<'_, 'a>, t: Ty) -> &'a str {
    match cx.adt(t) {
        Some((n, "core" | "alloc" | "std")) => n,
        _ => "",
    }
}

/// The arguments of a struct or enum.
pub fn adt_args(cx: &Cx, t: Ty) -> Vec<Ty> {
    match cx.kind(t) {
        Kind::Adt(_, l) => cx.low.c.t.get(l).to_vec(),
        _ => vec![],
    }
}

/// `T` of `Option<T>`.
pub fn option_of(cx: &Cx, t: Ty) -> Option<Ty> {
    (std_adt(cx, t) == "Option").then(|| adt_args(cx, t).first().copied()).flatten()
}

pub fn is_copy(cx: &mut Cx, t: Ty) -> bool {
    let copy = cx.low.c.lang.copy;
    !matches!(cx.kind(t), Kind::Param(..) | Kind::Error) && cx.low.holds(copy, t)
}

pub fn is_int(cx: &Cx, t: Ty) -> bool {
    matches!(cx.kind(t), Kind::Prim(p) if ftl_types::ty::is_int(p))
}

pub fn lit_int(tree: &Tree, x: Id) -> Option<u128> {
    match tree.exprs[x as usize].e {
        E::Int(n) if is_prim_int(tree, x) => Some(n.get()),
        _ => None,
    }
}

pub(super) fn is_prim_int(tree: &Tree, x: Id) -> bool {
    let t = ty(tree, x);
    t != ftl_types::ty::BOOL && t != ftl_types::ty::CHAR
}

pub fn lit_bool(tree: &Tree, x: Id) -> Option<bool> {
    match tree.exprs[x as usize].e {
        E::Int(n) if ty(tree, x) == ftl_types::ty::BOOL => Some(n.get() != 0),
        _ => None,
    }
}

pub fn lit_str(tree: &Tree, x: Id) -> Option<&[u8]> {
    match &tree.exprs[strip(tree, x) as usize].e {
        E::Str(s) => Some(s),
        _ => None,
    }
}

/// The body of a block that only gives a value, which may be nested.
pub fn peel_block(tree: &Tree, mut x: Id) -> Id {
    while let E::Block(ref stmts, Some(end)) = tree.exprs[x as usize].e
        && stmts.is_empty()
    {
        x = end;
    }
    x
}
