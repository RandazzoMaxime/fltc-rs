//! Names of methods that promise a way of taking `self` or of giving a value.

use ftl_syntax::Kind as K;
use ftl_syntax::parse::qual;
use ftl_types::ty::{Kind, Ty};

use crate::rules::mutil::*;
use crate::{Cx, Group, Lint, Pass, Rule, lint};
use crate::rules::m_signatures_b::*;

pub(super) static TRAIT: Lint = lint("clippy::should_implement_trait", Group::Style);

pub(super) static SELF: Lint = lint("clippy::wrong_self_convention", Group::Style);

pub(super) static NEW: Lint = lint("clippy::new_ret_no_self", Group::Style);

pub static RULES: &[Rule] = &[
    Rule { lints: &[&NEW], pass: Pass::Item(look) },
    Rule { lints: &[&TRAIT, &SELF], pass: Pass::Finish(exported) },
];

/// How `self` is taken.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Take {
    Value,
    Ref,
    RefMut,
    No,
}

/// What a method gives, as written.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Gives {
    Unit,
    Bool,
    Any,
    Reference,
}

use Gives::{Any, Bool, Reference, Unit};

use Take::{No, Ref, RefMut, Value};

/// Trait, method, parameters, `self`, result.
pub(super) const TRAITS: &[(&str, &str, usize, Take, Gives)] = &[
    ("std::ops::Add", "add", 2, Value, Any),
    ("std::convert::AsMut", "as_mut", 1, RefMut, Reference),
    ("std::convert::AsRef", "as_ref", 1, Ref, Reference),
    ("std::ops::BitAnd", "bitand", 2, Value, Any),
    ("std::ops::BitOr", "bitor", 2, Value, Any),
    ("std::ops::BitXor", "bitxor", 2, Value, Any),
    ("std::borrow::Borrow", "borrow", 1, Ref, Reference),
    ("std::borrow::BorrowMut", "borrow_mut", 1, RefMut, Reference),
    ("std::clone::Clone", "clone", 1, Ref, Any),
    ("std::cmp::Ord", "cmp", 2, Ref, Any),
    ("std::default::Default", "default", 0, No, Any),
    ("std::ops::Deref", "deref", 1, Ref, Reference),
    ("std::ops::DerefMut", "deref_mut", 1, RefMut, Reference),
    ("std::ops::Div", "div", 2, Value, Any),
    ("std::ops::Drop", "drop", 1, RefMut, Unit),
    ("std::cmp::PartialEq", "eq", 2, Ref, Bool),
    ("std::iter::FromIterator", "from_iter", 1, No, Any),
    ("std::str::FromStr", "from_str", 1, No, Any),
    ("std::hash::Hash", "hash", 2, Ref, Unit),
    ("std::ops::Index", "index", 2, Ref, Reference),
    ("std::ops::IndexMut", "index_mut", 2, RefMut, Reference),
    ("std::iter::IntoIterator", "into_iter", 1, Value, Any),
    ("std::ops::Mul", "mul", 2, Value, Any),
    ("std::ops::Neg", "neg", 1, Value, Any),
    ("std::iter::Iterator", "next", 1, RefMut, Any),
    ("std::ops::Not", "not", 1, Value, Any),
    ("std::ops::Rem", "rem", 2, Value, Any),
    ("std::ops::Shl", "shl", 2, Value, Any),
    ("std::ops::Shr", "shr", 2, Value, Any),
    ("std::ops::Sub", "sub", 2, Value, Any),
];

pub(super) struct Method {
    /// The parameter nodes that are not configured out, and the node of the result or 0.
    pub(super) params: Vec<u32>,
    pub(super) result: u32,
    pub(super) in_trait: bool,
    pub(super) of_trait: bool,
    pub(super) this: Ty,
}

pub(super) fn method(cx: &mut Cx) -> Option<Method> {
    let def = cx.def(cx.d);
    if def.kind != K::Fn || def.node == 0 || cx.from_macro(def.ast) {
        return None;
    }
    let parent = cx.def(def.parent);
    if !matches!(parent.kind, K::Impl | K::Trait) {
        return None;
    }
    let parts = cx.parts(cx.d);
    let ast = cx.ast(def.ast);
    let params = if parts[2] == 0 { vec![] } else { ast.list(parts[2]).iter().filter_map(|&p| cx.low.c.r.strip(def.ast, p)).collect() };
    let in_trait = parent.kind == K::Trait;
    let this = if in_trait { cx.low.c.self_ty(def.parent) } else { cx.low.c.implementation(def.parent).this };
    let of_trait = !in_trait && cx.parts(def.parent)[1] != 0;
    Some(Method { params, result: parts[3], in_trait, of_trait, this })
}

/// Whether the first parameter is `self`.
pub(super) fn has_self(cx: &Cx, m: &Method) -> bool {
    let def = cx.def(cx.d);
    m.params.first().is_some_and(|&p| {
        let n = cx.ast(def.ast).nodes[p as usize];
        // `self: Pin<&mut Self>` is not one of the short forms.
        n.kind == K::SelfParam && n.b == 0
    })
}

/// Whether a type is `Copy`; `Self` of a trait is if the trait asks for it.
pub(super) fn copies(cx: &mut Cx, t: Ty) -> bool {
    let trait_of = cx.def(cx.d).parent;
    if cx.def(trait_of).kind == K::Trait && matches!(cx.kind(t), Kind::Param(..)) {
        let copy = cx.low.c.lang.copy;
        return cx.low.c.supertraits(trait_of).iter().any(|s| s.0 == copy);
    }
    is_copy(cx, t)
}

pub(super) fn takes(cx: &mut Cx, take: Take, this: Ty, first: Ty) -> bool {
    let value = first == this
        || matches!(std_adt(cx, first), "Box" | "Rc" | "Arc") && adt_args(cx, first).first() == Some(&this);
    let reference = |cx: &Cx, mutable: bool| cx.kind(first) == Kind::Ref(mutable, this);
    match take {
        Value => value,
        Ref => reference(cx, false) || first == this && copies(cx, this),
        RefMut => reference(cx, true),
        No => !value && !reference(cx, false) && !reference(cx, true),
    }
}

pub(super) fn look(cx: &mut Cx) {
    let Some(m) = method(cx) else { return };
    let name = cx.name(cx.d);
    new_ret_no_self(cx, &m, name);
    let def = cx.def(cx.d);
    let ast = cx.ast(def.ast);
    let convention = convention(cx, &m, name);
    let trait_name = TRAITS.iter().find(|t| t.1 == name);
    if convention.is_none() && trait_name.is_none() {
        return;
    }
    let first = cx.low.c.sig(cx.d).params.first().copied();
    // `should_implement_trait`: what an exported method of a type is taken for.
    if let Some(&(path, _, count, take, gives)) = trait_name
        && !m.in_trait
        && !m.of_trait
        && m.params.len() == count
        && cx.parts(cx.d)[5] & (qual::UNSAFE | qual::CONST | qual::ASYNC | qual::EXTERN) == 0
    {
        let result = m.result;
        let kind = if result == 0 {
            Unit
        } else {
            match ast.nodes[result as usize].kind {
                K::Ref | K::RefMut => Reference,
                K::TupleType if ast.list(ast.nodes[result as usize].a).is_empty() => Unit,
                _ if crate::syntax::snippet(cx.low.c.r.s, def.ast, result) == "bool" => Bool,
                _ => Any,
            }
        };
        let fits = match gives {
            Any => kind != Unit,
            _ => kind == gives,
        };
        let lifetimes = name == "next" && crate::syntax::snippet(cx.low.c.r.s, def.ast, def.node).split('(').next().unwrap_or("").contains('\'');
        if fits && !lifetimes && first.is_none_or(|t| takes(cx, take, m.this, t)) {
            cx.fact(format!("trait-like {} {path}", cx.d));
        }
    }
    if let Some((what, kinds)) = convention
        && has_self(cx, &m)
        && let Some(first) = first
        && !kinds.iter().any(|&k| takes(cx, k, m.this, first))
    {
        let description: Vec<&str> = kinds
            .iter()
            .map(|k| match k {
                Value => "`self` by value",
                Ref => "`self` by reference",
                RefMut => "`self` by mutable reference",
                No => "no `self`",
            })
            .collect();
        cx.fact(format!("self-like {} {what} usually take {}", cx.d, description.join(" or ")));
    }
}

/// What the name of a method says about how it takes `self`.
pub(super) fn convention(cx: &mut Cx, m: &Method, name: &str) -> Option<(String, &'static [Take])> {
    let starts = |p: &str| name.starts_with(p) && name != p;
    let called = |s: &str| format!("methods called {s}");
    let found: (String, &'static [Take]) = if name == "new" {
        (called("`new`"), &[No])
    } else if starts("as_") {
        (called("`as_*`"), &[Ref, RefMut])
    } else if starts("from_") {
        (called("`from_*`"), &[No])
    } else if starts("into_") {
        (called("`into_*`"), &[Value])
    } else if starts("is_") {
        (called("`is_*`"), &[RefMut, Ref, No])
    } else if name == "to_mut" {
        (called("`to_mut`"), &[RefMut])
    } else if starts("to_") && name.ends_with("_mut") {
        ("methods with the following characteristics: (`to_*` and `*_mut`)".into(), &[RefMut])
    } else if starts("to_") && !m.in_trait {
        let copy = copies(cx, m.this);
        let what = format!("methods with the following characteristics: (`to_*` and `self` type is{} `Copy`)", if copy { "" } else { " not" });
        // Only outside of an implementation of a trait.
        if m.of_trait {
            return None;
        }
        (what, if copy { &[Value] } else { &[Ref] })
    } else {
        return None;
    };
    // A trait implementation follows the trait, but for `to_*`.
    (!m.of_trait).then_some(found)
}

pub(super) fn new_ret_no_self(cx: &mut Cx, m: &Method, name: &str) {
    if name != "new" || m.of_trait {
        return;
    }
    let ret = cx.low.c.sig(cx.d).ret;
    if cx.parts(cx.d)[5] & qual::ASYNC != 0 || mentions(cx, ret, m.this, m.in_trait) {
        return;
    }
    let def = cx.def(cx.d);
    cx.emit(&NEW, (def.ast, def.node), "methods called `new` usually return `Self`", vec![]);
}
