//! Conversions that cannot fail but are written as if they could, and `to_string` through a reference.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::{Kind, Ty};

use crate::rules::mutil::*;
use crate::{Cx, Group, Lint, MethodOf, NOWHERE, Pass, Rule, lint};

static FALLIBLE: Lint = lint("clippy::unnecessary_fallible_conversions", Group::Style);
static TO_STRING: Lint = lint("clippy::inefficient_to_string", Group::Pedantic);

pub static RULES: &[Rule] = &[Rule { lints: &[&FALLIBLE, &TO_STRING], pass: Pass::Body(conversions) }];

fn conversions(cx: &mut Cx, tree: &Tree) {
    for k in 0..tree.exprs.len() as Id {
        let E::Call(f, ref args) = tree.exprs[k as usize].e else { continue };
        let at = tree.spans[k as usize];
        let kind = node_kind(cx, at);
        if args.len() != 1 || !matches!(kind, K::Method | K::Call) || macro_written(cx, at) {
            continue;
        }
        let Some(d) = cx.called(tree, f) else { continue };
        let Some(MethodOf::Trait(of, "core" | "alloc")) = cx.method_of(d) else { continue };
        match (of, cx.name(d)) {
            ("TryInto", "try_into") | ("TryFrom", "try_from") => {
                let from = tree.exprs[args[0] as usize].ty;
                let Some((to, error)) = result_of(cx, tree.exprs[k as usize].ty) else { continue };
                // `Infallible` is the error of what `From` gives through the blanket impl.
                let never = matches!(cx.kind(error), Kind::Never) || cx.adt(error).is_some_and(|a| a.0 == "Infallible");
                if to == from || !never || written_try_from(cx, to) {
                    continue;
                }
                // From the name of the method, or from the path that is called.
                let place = if kind == K::Method { (at.0, at.1 | ftl_expand::BY_TOKEN) } else { tree.spans[f as usize] };
                let note = format!("note: converting `{}` to `{}` cannot fail", cx.low.c.show(from), cx.low.c.show(to));
                let use_ = match (kind, cx.name(d)) {
                    (K::Method, _) => "into",
                    (_, "try_into") => "Into::into",
                    _ => "From::from",
                };
                let notes = vec![(NOWHERE, note), (NOWHERE, format!("help: use `{use_}`"))];
                cx.emit(&FALLIBLE, place, "use of a fallible conversion when an infallible one could be used", notes);
            }
            ("ToString", "to_string") if kind == K::Method && !cx.msrv_is(1, 82) => {
                to_string(cx, tree, k, args[0]);
            }
            _ => {}
        }
    }
}

fn result_of(cx: &Cx, t: Ty) -> Option<(Ty, Ty)> {
    match (std_adt(cx, t), &adt_args(cx, t)[..]) {
        ("Result", &[a, b]) => Some((a, b)),
        _ => None,
    }
}

/// Whether a `TryFrom` into the type is written in this crate, which may fail with `Infallible` without a `From`.
fn written_try_from(cx: &mut Cx, to: Ty) -> bool {
    let Kind::Adt(wanted, _) = cx.kind(to) else { return false };
    if cx.def(wanted).krate != cx.krate() {
        return false;
    }
    let defs: Vec<u32> = cx.defs().collect();
    defs.into_iter().any(|d| {
        cx.def(d).kind == K::Fn && cx.name(d) == "try_from" && {
            let parent = cx.def(d).parent;
            cx.def(parent).kind == K::Impl && {
                let this = cx.low.c.implementation(parent).this;
                matches!(cx.kind(this), Kind::Adt(a, _) if a == wanted)
            }
        }
    })
}

/// `x.to_string()` where `x` is `&&str`: before Rust 1.82 that goes through `Display`.
fn to_string(cx: &mut Cx, tree: &Tree, k: Id, recv: Id) {
    let Kind::Ref(_, this) = cx.kind(tree.exprs[recv as usize].ty) else { return };
    let mut base = this;
    let mut count = 0;
    while let Kind::Ref(_, t) = cx.kind(base) {
        (base, count) = (t, count + 1);
    }
    let fast = matches!(cx.kind(base), Kind::Prim(p) if ftl_resolve::PRIMITIVES[p as usize] == "str")
        || std_adt(cx, base) == "String"
        || std_adt(cx, base) == "Cow" && matches!(adt_args(cx, base).first(), Some(&t) if matches!(cx.kind(t), Kind::Prim(p) if ftl_resolve::PRIMITIVES[p as usize] == "str"));
    if count == 0 || !fast {
        return;
    }
    let inner = strip(tree, recv);
    let arg = tree.exprs[inner as usize].ty;
    let (self_ty, base) = (cx.low.c.show(this), cx.low.c.show(base));
    let msg = format!("calling `to_string` on `{}`", cx.low.c.show(arg));
    let help = format!("help: `{self_ty}` implements `ToString` through a slower blanket impl, but `{base}` has a fast specialization of `ToString`");
    let try_ = format!("help: try dereferencing the receiver: `({}{}).to_string()`", "*".repeat(count), text(cx, tree, inner));
    cx.emit(&TO_STRING, tree.spans[k as usize], msg, vec![(NOWHERE, help), (NOWHERE, try_)]);
}
