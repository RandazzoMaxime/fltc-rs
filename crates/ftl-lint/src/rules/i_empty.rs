//! `len_zero` and `comparison_to_empty`: asking whether something is empty by its length or by an empty value.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, P, Tree};
use ftl_types::ty::Kind;

use super::mutil::{lit_int, lit_str, mcall_any, strip, text};
use crate::expr::{at, binary, without_deref};
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static LEN_ZERO: Lint = lint("clippy::len_zero", Group::Style);
static TO_EMPTY: Lint = lint("clippy::comparison_to_empty", Group::Style);

pub static RULES: &[Rule] = &[Rule { lints: &[&LEN_ZERO, &TO_EMPTY], pass: Pass::Body(run) }];

fn has_is_empty(cx: &mut Cx, tree: &Tree, x: Id) -> bool {
    let t = cx.peel(tree.exprs[x as usize].ty);
    match cx.kind(t) {
        Kind::Slice(_) | Kind::Array(..) => true,
        Kind::Prim(p) => ftl_resolve::PRIMITIVES[p as usize] == "str",
        Kind::Adt(d, _) => {
            let f = cx.low.inherent(d, "is_empty");
            f != 0 && cx.def(f).kind == K::Fn && takes_self_only(cx, f)
        }
        _ => false,
    }
}

fn takes_self_only(cx: &Cx, f: u32) -> bool {
    let def = cx.def(f);
    // Of a library, the signature is not looked at.
    if def.node == 0 || def.krate != cx.krate() {
        return true;
    }
    let params = cx.parts(f)[2];
    let list = cx.ast(def.ast).list(params);
    params != 0 && list.len() == 1 && cx.ast(def.ast).nodes[list[0] as usize].kind == K::SelfParam
}

/// `x.eq("")` and `if let [] = x`.
fn written_otherwise(cx: &mut Cx, tree: &Tree, k: Id) {
    let span = at(tree, k);
    let empty = |x: Id| lit_str(tree, x).is_some_and(|s| s.is_empty()) || matches!(tree.exprs[strip(tree, x) as usize].e, E::Array(ref l) if l.is_empty());
    if let E::Let(p, init) = tree.exprs[k as usize].e {
        let nothing = match tree.pats[without_deref(tree, p) as usize].p {
            P::Slice(ref before, None, ref after) => before.is_empty() && after.is_empty(),
            P::Value(v) => empty(v),
            _ => false,
        };
        let own = strip(tree, init);
        if nothing && has_is_empty(cx, tree, own) {
            let help = format!("help: using `is_empty` is clearer and more explicit: `{}.is_empty()`", text(cx, tree, own));
            cx.emit(&TO_EMPTY, span, "comparison to empty slice using `if let`", vec![(NOWHERE, help)]);
        }
    } else if let Some(m) = mcall_any(cx, tree, k)
        && m.of == "PartialEq"
        && matches!(m.name, "eq" | "ne")
        && m.args.len() == 1
        && empty(m.args[0])
        && has_is_empty(cx, tree, m.recv)
    {
        let not = if m.name == "ne" { "!" } else { "" };
        let help = format!("help: using `{not}is_empty` is clearer and more explicit: `{not}{}.is_empty()`", text(cx, tree, m.recv));
        cx.emit(&TO_EMPTY, span, "comparison to empty slice", vec![(NOWHERE, help)]);
    }
}

fn run(cx: &mut Cx, tree: &Tree) {
    if cx.name(cx.d) == "is_empty" {
        return;
    }
    for k in 0..tree.exprs.len() as Id {
        let span = at(tree, k);
        if !cx.macro_written(span) {
            written_otherwise(cx, tree, k);
        }
        let Some((op, a, b)) = binary(cx, tree, k) else { continue };
        if !matches!(op, K::Eq | K::Ne | K::Lt | K::Gt | K::Le | K::Ge) || cx.macro_written(span) {
            continue;
        }
        // The operands, the negation and the number that the length is compared with.
        let tries: &[(Id, Id, &str, u128)] = &match op {
            K::Eq => [(a, b, "", 0), (b, a, "", 0)],
            K::Ne => [(a, b, "!", 0), (b, a, "!", 0)],
            K::Gt => [(a, b, "!", 0), (b, a, "", 1)],
            K::Lt => [(a, b, "", 1), (b, a, "!", 0)],
            K::Ge => [(a, b, "!", 1), (a, b, "!", 1)],
            _ => [(b, a, "!", 1), (b, a, "!", 1)],
        };
        let mut said = [false; 2];
        for (i, &(left, right, not, number)) in tries.iter().enumerate() {
            if matches!(op, K::Ge | K::Le) && i > 0 || said[0] {
                break;
            }
            if let Some(n) = lit_int(tree, right)
                && let Some(m) = mcall_any(cx, tree, left)
            {
                if n == number && m.name == "len" && m.args.is_empty() && !cx.macro_written(m.at) && has_is_empty(cx, tree, m.recv) {
                    let what = if number == 0 { "zero" } else { "one" };
                    let help = format!("help: using `{not}is_empty` is clearer and more explicit: `{not}{}.is_empty()`", text(cx, tree, m.recv));
                    cx.emit(&LEN_ZERO, span, format!("length comparison to {what}"), vec![(NOWHERE, help)]);
                    said[i] = true;
                }
                continue;
            }
            if !matches!(op, K::Eq | K::Ne) {
                continue;
            }
            let other = strip(tree, right);
            let empty = lit_str(tree, right).is_some_and(|s| s.is_empty()) || matches!(tree.exprs[other as usize].e, E::Array(ref l) if l.is_empty());
            let own = strip(tree, left);
            if empty && !cx.macro_written(at(tree, right)) && has_is_empty(cx, tree, own) {
                let help = format!("help: using `{not}is_empty` is clearer and more explicit: `{not}{}.is_empty()`", text(cx, tree, own));
                cx.emit(&TO_EMPTY, span, "comparison to empty slice", vec![(NOWHERE, help)]);
                said[i] = true;
            }
        }
    }
}
