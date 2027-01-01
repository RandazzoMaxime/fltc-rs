//! `manual_take`, `cmp_null`, `from_raw_with_void_ptr` and `manual_main_separator_str`.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Stmt, Tree};
use ftl_types::ty::Kind;

use super::mutil::{lit_bool, mcall_any, path_call, peel_block, same, std_adt, std_name, strip, text};
use crate::expr::{at, binary};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static TAKE: Lint = lint("clippy::manual_take", Group::Complexity);
static NULL: Lint = lint("clippy::cmp_null", Group::Style);
static VOID: Lint = lint("clippy::from_raw_with_void_ptr", Group::Suspicious);
static SEPARATOR: Lint = lint("clippy::manual_main_separator_str", Group::Complexity);

pub static RULES: &[Rule] = &[Rule { lints: &[&TAKE, &NULL, &VOID, &SEPARATOR], pass: Pass::Body(run) }];

/// `if x { x = false; true } else { false }`
fn take(cx: &mut Cx, tree: &Tree, k: Id) {
    let E::If(cond, then, Some(other)) = tree.exprs[k as usize].e else { return };
    let E::Block(ref stmts, Some(yes)) = tree.exprs[then as usize].e else { return };
    let &[Stmt::Expr(assign)] = &stmts[..] else { return };
    let E::Assign(to, value) = tree.exprs[assign as usize].e else { return };
    let path = |x: Id| matches!(tree.exprs[strip(tree, x) as usize].e, E::Local(_) | E::Static(_));
    if !path(cond) || !path(to) || !same(cx, tree, cond, to) || lit_bool(tree, value) != Some(false) || !cx.msrv_is(1, 40) {
        return;
    }
    let (Some(then_bool), Some(else_bool)) = (lit_bool(tree, yes), lit_bool(tree, peel_block(tree, other))) else { return };
    if then_bool != else_bool {
        let not = if then_bool { "" } else { "!" };
        let help = format!("help: use: `{not}std::mem::take(&mut {})`", text(cx, tree, cond));
        cx.emit(&TAKE, at(tree, k), "manual implementation of `mem::take`", vec![(NOWHERE, help)]);
    }
}

fn run(cx: &mut Cx, tree: &Tree) {
    for k in 0..tree.exprs.len() as Id {
        let span = at(tree, k);
        if cx.macro_written(span) {
            continue;
        }
        take(cx, tree, k);
        if let Some((K::Eq | K::Ne, a, b)) = binary(cx, tree, k) {
            let null = |x: Id| path_call(cx, tree, strip(tree, x)).is_some_and(|(d, args)| args.is_empty() && matches!(std_name(cx, d), "null" | "null_mut"));
            if null(a) || null(b) {
                cx.emit(&NULL, span, "comparing with null is better expressed by the `.is_null()` method", vec![]);
            }
        }
        if let E::Call(f, ref args) = tree.exprs[k as usize].e
            && args.len() == 1
            && let Some(d) = cx.called(tree, f)
            && std_name(cx, d) == "from_raw"
            && let Kind::Ptr(_, to) = cx.kind(tree.exprs[args[0] as usize].ty)
            && cx.adt(to).is_some_and(|t| t.0 == "c_void")
            && let t @ ("Box" | "Rc" | "Arc" | "Weak") = std_adt(cx, tree.exprs[k as usize].ty)
        {
            let help = "help: cast this to a pointer of the appropriate type";
            cx.emit(&VOID, span, format!("creating a `{t}` from a void raw pointer"), vec![(at(tree, args[0]), help.into())]);
        }
        // `&MAIN_SEPARATOR.to_string()` where a `&str` is wanted.
        if let E::Ref(false, y) = tree.exprs[k as usize].e
            && let Some(m) = mcall_any(cx, tree, y)
            && m.name == "to_string"
            && m.args.is_empty()
            && let E::Const(d, _) = tree.exprs[m.recv as usize].e
            && std_name(cx, d) == "MAIN_SEPARATOR"
            && cx.msrv_is(1, 68)
            && (0..tree.exprs.len() as Id).any(|e| at(tree, e) == span && matches!(cx.kind(tree.exprs[e as usize].ty), Kind::Ref(false, s) if cx.kind(s) != cx.kind(tree.exprs[y as usize].ty) && std_adt(cx, s) != "String"))
        {
            let help = "help: replace with: `std::path::MAIN_SEPARATOR_STR`";
            cx.emit(&SEPARATOR, span, "taking a reference on `std::path::MAIN_SEPARATOR` conversion to `String`", vec![(NOWHERE, help.into())]);
        }
    }
}
