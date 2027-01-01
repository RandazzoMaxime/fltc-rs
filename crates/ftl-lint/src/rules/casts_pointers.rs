//! Casts of pointers that a method says more safely, and `as _`.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::{Kind, Ty};

use crate::expr::{self, ty, written};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint, syntax};

static PTR_AS_PTR: Lint = lint("clippy::ptr_as_ptr", Group::Pedantic);
static CONSTNESS: Lint = lint("clippy::ptr_cast_constness", Group::Pedantic);
static UNDERSCORE: Lint = lint("clippy::as_underscore", Group::Restriction);
static BORROW: Lint = lint("clippy::borrow_as_ptr", Group::Pedantic);
static REF_AS_PTR: Lint = lint("clippy::ref_as_ptr", Group::Pedantic);

pub static RULES: &[Rule] = &[Rule { lints: &[&PTR_AS_PTR, &CONSTNESS, &UNDERSCORE, &BORROW, &REF_AS_PTR], pass: Pass::Body(casts) }];

fn casts(cx: &mut Cx, tree: &Tree) {
    for k in expr::walk(cx, tree).order {
        let E::Cast(inner) = tree.exprs[k as usize].e else { continue };
        if !written(cx, tree, k) || expr::node(cx, tree, k) != K::Cast {
            continue;
        }
        let at = expr::at(tree, k);
        let n = cx.ast(at.0).nodes[at.1 as usize];
        let target = cx.ast(at.0).nodes[n.b as usize];
        if syntax::snippet(cx.low.c.r.s, at.0, n.b) == "_" {
            let t = cx.low.c.show(ty(tree, k));
            cx.emit(&UNDERSCORE, at, "using `as _` conversion", vec![(NOWHERE, format!("help: consider giving the type explicitly: `{t}`"))]);
        }
        let inner = expr::unadjusted(tree, inner);
        let (from, to) = (ty(tree, inner), ty(tree, k));
        let Kind::Ptr(to_mutable, pointee) = cx.kind(to) else { continue };
        let value = cx.ast(at.0).nodes[n.a as usize];
        if let Kind::Ptr(from_mutable, from_pointee) = cx.kind(from)
            && !matches!(value.kind, K::Ref | K::RefMut)
        {
            if from_mutable == to_mutable {
                ptr_as_ptr(cx, tree, k, inner, pointee, target);
            } else if from_pointee == pointee && cx.msrv_is(1, 65) {
                let way = if to_mutable { "mut" } else { "const" };
                let help = format!("help: try `pointer::cast_{way}`, a safer alternative: `{}.cast_{way}()`", expr::snippet(cx, tree, inner));
                cx.emit(&CONSTNESS, at, "`as` casting between raw pointers while changing only its constness", vec![(NOWHERE, help)]);
            }
        } else if matches!(value.kind, K::Ref | K::RefMut) {
            borrow(cx, tree, k, value.a, pointee, to_mutable);
        } else if let Kind::Ref(from_mutable, referent) = cx.kind(from)
            && (referent == pointee)
            && !expr::in_const(cx)
            && cx.msrv_is(1, 76)
        {
            let way = if to_mutable && from_mutable { "from_mut" } else { "from_ref" };
            let help = format!("help: try: `std::ptr::{way}({})`", expr::snippet(cx, tree, inner));
            cx.emit(&REF_AS_PTR, at, "reference as raw pointer", vec![(NOWHERE, help)]);
        }
    }
}

fn ptr_as_ptr(cx: &mut Cx, tree: &Tree, k: Id, inner: Id, pointee: Ty, target: ftl_syntax::ast::Node) {
    if !cx.low.c.is_sized(pointee) || !cx.msrv_is(1, 38) {
        return;
    }
    let at = expr::at(tree, k);
    let turbofish = match target.kind {
        K::Wild => String::new(),
        K::PtrConst | K::PtrMut => match syntax::snippet(cx.low.c.r.s, at.0, target.a) {
            "_" => String::new(),
            t => format!("::<{t}>"),
        },
        _ => return,
    };
    let help = format!("help: try `pointer::cast`, a safer alternative: `{}.cast{turbofish}()`", expr::snippet(cx, tree, inner));
    cx.emit(&PTR_AS_PTR, at, "`as` casting between raw pointers without changing their constness", vec![(NOWHERE, help)]);
}

/// `&x as *const T`
fn borrow(cx: &mut Cx, tree: &Tree, k: Id, operand: u32, pointee: Ty, mutable: bool) {
    let at = expr::at(tree, k);
    let place = syntax::snippet(cx.low.c.r.s, at.0, operand);
    // A raw borrow needs a place.
    let n = cx.ast(at.0).nodes[operand as usize];
    if matches!(n.kind, K::Literal | K::Call | K::Method | K::Struct | K::ArrayExpr | K::Tuple) || !cx.msrv_is(1, 82) {
        return;
    }
    let _ = pointee;
    let way = if mutable { "mut" } else { "const" };
    let help = format!("help: try: `&raw {way} {place}`");
    cx.emit(&BORROW, at, "borrow as raw pointer", vec![(NOWHERE, help)]);
}
