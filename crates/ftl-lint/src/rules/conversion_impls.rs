//! `from_over_into` and `inherent_to_string`: a method where there is a trait for it.

use ftl_syntax::Kind as K;
use ftl_types::ty::Kind;

use crate::{Cx, Group, Lint, MethodOf, NOWHERE, Pass, Rule, help, lint};

static FROM_OVER_INTO: Lint = lint("clippy::from_over_into", Group::Style);
static TO_STRING: Lint = lint("clippy::inherent_to_string", Group::Style);
static SHADOW: Lint = lint("clippy::inherent_to_string_shadow_display", Group::Correctness);

pub static RULES: &[Rule] = &[
    Rule { lints: &[&FROM_OVER_INTO], pass: Pass::Item(from_over_into) },
    Rule { lints: &[&TO_STRING, &SHADOW], pass: Pass::Item(to_string) },
];

fn from_over_into(cx: &mut Cx) {
    let def = cx.def(cx.d);
    if def.kind != K::Impl || def.node == 0 || cx.from_macro(def.ast) || !help::msrv(cx, 1, 41) {
        return;
    }
    let of = cx.low.c.implementation(cx.d);
    let Some((tr, _)) = of.of else { return };
    if cx.name(tr) != "Into" || cx.crate_of(tr) != "core" {
        return;
    }
    let mut items = cx.defs().filter(|&d| cx.def(d).parent == cx.d && cx.def(d).kind == K::Fn);
    if items.next().is_none() || items.next().is_some() {
        return;
    }
    // `impl<T> From<T>` for the type would conflict with the new impl.
    let this = of_this(cx, cx.d);
    let impls: Vec<u32> = cx.defs().filter(|&d| cx.def(d).kind == K::Impl).collect();
    let blanket = impls.into_iter().any(|d| {
        let other = cx.low.c.implementation(d);
        let Some((tr, args)) = other.of else { return false };
        let same = cx.name(tr) == "From" && of_this(cx, d) == this && this.is_some();
        same && cx.low.c.t.get(args).iter().any(|&a| matches!(cx.kind(a), Kind::Param(..)))
    });
    if blanket {
        return;
    }
    let text = "an implementation of `From` is preferred since it gives you `Into<_>` for free where the reverse isn't true";
    let notes = vec![(NOWHERE, "help: replace the `Into` implementation with `From`".into())];
    cx.emit(&FROM_OVER_INTO, (def.ast, def.node), text, notes);
}

/// The struct or enum that an impl is on.
fn of_this(cx: &mut Cx, d: u32) -> Option<u32> {
    let this = cx.low.c.implementation(d).this;
    match cx.kind(this) {
        Kind::Adt(t, _) => Some(t),
        _ => None,
    }
}

fn to_string(cx: &mut Cx) {
    let def = cx.def(cx.d);
    if def.kind != K::Fn || def.node == 0 || cx.from_macro(def.ast) || cx.name(cx.d) != "to_string" {
        return;
    }
    let parts = cx.parts(cx.d);
    let ast = cx.ast(def.ast);
    let params = if parts[2] == 0 { &[][..] } else { ast.list(parts[2]) };
    if params.len() != 1 || ast.nodes[params[0] as usize].kind != K::SelfParam {
        return;
    }
    if help::qualifier(cx, cx.d, "unsafe") || help::qualifier(cx, cx.d, "extern") {
        return;
    }
    let head = help::signature(cx, cx.d);
    let Some(generics) = head.split_once('(').map(|h| h.0) else { return };
    // Only lifetimes may be generic.
    if generics.split_once('<').is_some_and(|g| g.1.trim_end().trim_end_matches('>').split(',').any(|p| !p.trim().is_empty() && !p.trim().starts_with('\''))) {
        return;
    }
    let Some(MethodOf::Type(this)) = cx.method_of(cx.d) else { return };
    let ret = cx.low.c.sig(cx.d).ret;
    if !help::is_std(cx, ret, "String") {
        return;
    }
    let this = cx.peel(this);
    let adt = |cx: &Cx, t| match cx.kind(t) {
        Kind::Adt(d, _) => Some(d),
        _ => None,
    };
    let target = adt(cx, this);
    let impls: Vec<u32> = cx.defs().filter(|&d| cx.def(d).kind == K::Impl).collect();
    let display = target.is_some()
        && impls.into_iter().any(|d| {
            let of = cx.low.c.implementation(d);
            let (this, tr) = (of.this, of.of.map(|t| t.0));
            tr.is_some_and(|tr| cx.name(tr) == "Display") && adt(cx, this) == target
        });
    let ty = cx.low.c.show(this);
    let at = (def.ast, def.node);
    if display {
        let text = format!("type `{ty}` implements inherent method `to_string(&self) -> String` which shadows the implementation of `Display`");
        cx.emit(&SHADOW, at, text, vec![(NOWHERE, format!("help: remove the inherent method from type `{ty}`"))]);
    } else {
        let text = format!("implementation of inherent method `to_string(&self) -> String` for type `{ty}`");
        cx.emit(&TO_STRING, at, text, vec![(NOWHERE, format!("help: implement trait `Display` for type `{ty}` instead"))]);
    }
}
