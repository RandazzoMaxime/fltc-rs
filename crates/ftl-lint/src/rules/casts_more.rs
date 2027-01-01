//! A cast of a function, of the result of `as_ptr`, or to a pointer to `_`.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Tree};
use ftl_types::ty::Kind;

use crate::expr::{self, ty, written};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint, syntax};

static FN_ANY: Lint = lint("clippy::fn_to_numeric_cast_any", Group::Restriction);
static AS_PTR_MUT: Lint = lint("clippy::as_ptr_cast_mut", Group::Nursery);
static POINTER_UNDERSCORE: Lint = lint("clippy::as_pointer_underscore", Group::Restriction);

pub static RULES: &[Rule] = &[Rule { lints: &[&FN_ANY, &AS_PTR_MUT, &POINTER_UNDERSCORE], pass: Pass::Body(casts) }];

fn casts(cx: &mut Cx, tree: &Tree) {
    for k in expr::walk(cx, tree).order {
        let E::Cast(inner) = tree.exprs[k as usize].e else { continue };
        if !written(cx, tree, k) || expr::node(cx, tree, k) != K::Cast {
            continue;
        }
        let at = expr::at(tree, k);
        let n = cx.ast(at.0).nodes[at.1 as usize];
        let target = cx.ast(at.0).nodes[n.b as usize];
        let inner = expr::unadjusted(tree, inner);
        let (from, to) = (ty(tree, inner), ty(tree, k));
        if matches!(cx.kind(from), Kind::FnDef(..) | Kind::FnPtr(..)) && expr::is_integer(cx, to) {
            let name = expr::snippet(cx, tree, inner);
            let shown = cx.low.c.show(to);
            let help = format!("help: did you mean to invoke the function?: `{name}() as {shown}`");
            cx.emit(&FN_ANY, at, format!("casting function pointer `{name}` to `{shown}`"), vec![(NOWHERE, help)]);
        }
        if !matches!(target.kind, K::PtrConst | K::PtrMut) {
            continue;
        }
        if syntax::snippet(cx.low.c.r.s, at.0, target.a) == "_" {
            let help = format!("help: use explicit type: `{}`", cx.low.c.show(to));
            cx.emit(&POINTER_UNDERSCORE, (at.0, n.b), "using inferred pointer cast", vec![(NOWHERE, help)]);
        }
        if let Kind::Ptr(true, pointee) = cx.kind(to)
            && matches!(cx.kind(from), Kind::Ptr(false, _))
            && expr::node(cx, tree, inner) == K::Method
            && let E::Call(f, ref args) = tree.exprs[inner as usize].e
            && args.len() == 1
            && cx.called(tree, f).is_some_and(|d| cx.name(d) == "as_ptr" && cx.low.c.sig(d).params.first().is_some_and(|&t| matches!(cx.kind(t), Kind::Ref(false, _))))
        {
            let receiver = expr::snippet(cx, tree, expr::unadjusted(tree, args[0]));
            let text = format!("casting the result of `as_ptr` to *mut {}", cx.low.c.show(pointee));
            cx.emit(&AS_PTR_MUT, at, text, vec![(NOWHERE, format!("help: replace with: `{receiver}.as_mut_ptr()`"))]);
        }
    }
}
