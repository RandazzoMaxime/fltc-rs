//! `non_canonical_clone_impl`, `non_canonical_partial_ord_impl` and `to_string_trait_impl`.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Stmt, Tree};
use ftl_types::ty::Ty;

use super::mutil::is_copy;
use super::mutil_c::implements;
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static CLONE: Lint = lint("clippy::non_canonical_clone_impl", Group::Suspicious);
static PARTIAL_ORD: Lint = lint("clippy::non_canonical_partial_ord_impl", Group::Suspicious);
static TO_STRING: Lint = lint("clippy::to_string_trait_impl", Group::Style);

pub static RULES: &[Rule] = &[
    Rule { lints: &[&CLONE, &PARTIAL_ORD], pass: Pass::Body(canonical) },
    Rule { lints: &[&TO_STRING], pass: Pass::Item(to_string) },
];

fn to_string(cx: &mut Cx) {
    let def = cx.def(cx.d);
    if def.kind != K::Impl || def.node == 0 || cx.from_macro(def.ast) {
        return;
    }
    let Some((tr, _)) = cx.low.c.implementation(cx.d).of else { return };
    if cx.name(tr) == "ToString" && matches!(cx.crate_of(tr), "alloc" | "std") {
        let notes = vec![(NOWHERE, "help: prefer implementing `Display` instead".into())];
        cx.emit(&TO_STRING, (def.ast, def.node), "direct implementation of `ToString`", notes);
    }
}

/// The value that the body gives: its end, or its only statement, with whether that is a `return`.
fn only(tree: &Tree) -> Option<(Id, bool)> {
    let mut x = tree.root;
    if let E::Block(ref stmts, end) = tree.exprs[x as usize].e {
        x = match (&**stmts, end) {
            ([], Some(e)) => e,
            ([Stmt::Expr(e)], None) => *e,
            _ => return None,
        };
    }
    // A `return` as a statement may be wrapped as a value that never comes.
    while let E::Never(y) | E::Coerce(y) = tree.exprs[x as usize].e {
        x = y;
    }
    match tree.exprs[x as usize].e {
        E::Return(Some(y)) => Some((y, true)),
        _ => Some((x, false)),
    }
}

/// The local of `self`.
fn this_local(tree: &Tree) -> Option<u32> {
    tree.params.first().and_then(|p| super::mutil_b::pat_local(tree, p.0))
}

/// The local that `x` reads, through references and dereferences.
fn local(tree: &Tree, mut x: Id) -> Option<u32> {
    loop {
        x = match tree.exprs[x as usize].e {
            E::Local(l) => return Some(l),
            E::Ref(_, y) | E::Deref(y) | E::Coerce(y) => y,
            _ => return None,
        };
    }
}

fn canonical(cx: &mut Cx, tree: &Tree) {
    let def = cx.def(cx.d);
    if def.kind != K::Fn || def.node == 0 || cx.from_macro(def.ast) || cx.derived(def.ast) {
        return;
    }
    let name = cx.name(cx.d);
    if !matches!(name, "clone" | "clone_from" | "partial_cmp") {
        return;
    }
    let parent = def.parent;
    if cx.def(parent).kind != K::Impl || cx.from_macro(cx.def(parent).ast) {
        return;
    }
    let of = cx.low.c.implementation(parent);
    let Some((tr, args)) = of.of else { return };
    let this: Ty = of.this;
    let (tr_name, krate) = (cx.name(tr), cx.crate_of(tr));
    if krate != "core" {
        return;
    }
    match (tr_name, name) {
        ("Clone", "clone") => {
            if !is_copy(cx, this) {
                return;
            }
            let deref_self = only(tree).is_some_and(|(x, _)| matches!(tree.exprs[x as usize].e, E::Deref(y) if local(tree, y) == this_local(tree) && matches!(tree.exprs[y as usize].e, E::Local(_))));
            if !deref_self {
                let at = tree.spans[tree.root as usize];
                cx.emit(&CLONE, at, "non-canonical implementation of `clone` on a `Copy` type", vec![(NOWHERE, "help: change this to: `{ *self }`".into())]);
            }
        }
        ("Clone", "clone_from") => {
            if is_copy(cx, this) {
                cx.emit(&CLONE, (def.ast, def.node), "unnecessary implementation of `clone_from` on a `Copy` type", vec![(NOWHERE, "help: remove it".into())]);
            }
        }
        ("PartialOrd", "partial_cmp") => {
            let same = cx.low.c.t.get(args).iter().all(|&a| a == this);
            if !same || tree.params.len() != 2 || !implements(cx, this, &["core", "cmp", "Ord"]) {
                return;
            }
            if only(tree).is_some_and(|(x, _)| some_cmp(cx, tree, x)) {
                return;
            }
            let p = cx.def(parent);
            cx.emit(&PARTIAL_ORD, (p.ast, p.node), "non-canonical implementation of `partial_cmp` on an `Ord` type", vec![(NOWHERE, "help: change this to: `{ Some(self.cmp(other)) }`".into())]);
        }
        _ => {}
    }
}

/// `Some(self.cmp(other))`, `Self::cmp(self, other).into()` and the like.
fn some_cmp(cx: &mut Cx, tree: &Tree, x: Id) -> bool {
    let E::Call(f, ref args) = tree.exprs[x as usize].e else { return false };
    let Some(d) = cx.called(tree, f) else { return false };
    if args.len() != 1 || !matches!(cx.name(d), "Some" | "into") {
        return false;
    }
    let E::Call(g, ref two) = tree.exprs[args[0] as usize].e else { return false };
    let Some(cmp) = cx.called(tree, g) else { return false };
    // `Ord::cmp`, not a method of the type that happens to have its name.
    let parent = cx.def(cmp).parent;
    let ord = match cx.def(parent).kind {
        K::Trait => cx.name(parent) == "Ord",
        K::Impl => cx.low.c.implementation(parent).of.is_some_and(|(t, _)| cx.name(t) == "Ord"),
        _ => false,
    };
    cx.name(cmp) == "cmp" && ord && two.len() == 2 && local(tree, two[0]) == this_local(tree)
}
