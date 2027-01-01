//! Vectors and arrays made from one value: `rc_clone_in_vec_init`, `repeat_vec_with_capacity`,
//! `zero_repeat_side_effects`.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};

use crate::{Cx, Group, Lint, MethodOf, NOWHERE, Pass, Rule, help, lint};

static RC_CLONE: Lint = lint("clippy::rc_clone_in_vec_init", Group::Suspicious);
static REPEAT_CAPACITY: Lint = lint("clippy::repeat_vec_with_capacity", Group::Suspicious);
static ZERO_REPEAT: Lint = lint("clippy::zero_repeat_side_effects", Group::Suspicious);

pub static RULES: &[Rule] = &[Rule { lints: &[&RC_CLONE, &REPEAT_CAPACITY, &ZERO_REPEAT], pass: Pass::Body(inits) }];

/// The function of the standard library that `x` calls: its name, the type or trait it is of, its arguments.
fn std_fn<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, x: Id) -> Option<(&'a str, &'a str, Vec<Id>)> {
    let E::Call(f, ref args) = tree.exprs[x as usize].e else { return None };
    let d = cx.called(tree, f)?;
    if !matches!(cx.crate_of(d), "core" | "alloc" | "std") {
        return None;
    }
    let of = match cx.method_of(d) {
        Some(MethodOf::Type(t)) => cx.adt(t).map_or("", |a| a.0),
        Some(MethodOf::Trait(t, _)) => t,
        None => "",
    };
    Some((cx.name(d), of, args.to_vec()))
}

fn inits(cx: &mut Cx, tree: &Tree) {
    for (k, x) in tree.exprs.iter().enumerate() {
        let k = k as Id;
        let a = tree.spans[k as usize].0;
        // `vec![elem; len]` calls `from_elem`; `[elem; len]` is an expression of its own.
        let (elem, len, call) = match x.e {
            E::Call(..) => {
                let Some((name, _, args)) = std_fn(cx, tree, k) else { continue };
                if name == "repeat" && args.len() == 1 && !cx.from_macro(a) {
                    if with_capacity(cx, tree, args[0]) && help::msrv(cx, 1, 28) {
                        let text = "repeating `Vec::with_capacity` using `iter::repeat`, which does not retain capacity";
                        let notes = vec![(NOWHERE, "note: none of the yielded `Vec`s will have the requested capacity".into())];
                        cx.emit(&REPEAT_CAPACITY, tree.spans[k as usize], text, notes);
                    }
                    continue;
                }
                if !name.starts_with("from_elem") || args.len() < 2 {
                    continue;
                }
                let Some(call) = help::from_call(cx, a, "vec") else { continue };
                (args[0], Some(args[1]), call)
            }
            E::Repeat(elem) if !cx.from_macro(a) => (elem, None, tree.spans[k as usize]),
            _ => continue,
        };
        if cx.from_macro(call.0) {
            continue;
        }
        // Only a length that is written as `0`.
        let zero = help::call_text(cx, call).trim_end_matches([')', ']', '}']).trim_end().rsplit_once(';').is_some_and(|(_, n)| n.trim() == "0");
        let effects = zero
            && help::any(cx, tree, elem, &mut |y| match tree.exprs[y as usize].e {
                // A constructor does nothing by itself.
                E::Call(f, _) => cx.called(tree, f).is_none_or(|d| cx.def(d).kind == K::Fn),
                E::CallTrait(..) => true,
                _ => false,
            });
        if effects {
            let text = "expression with side effects as the initial value in a zero-sized array initializer";
            let notes = vec![(NOWHERE, "help: consider performing the side effect separately".into())];
            cx.emit(&ZERO_REPEAT, call, text, notes);
        }
        let Some(len) = len else { continue };
        if with_capacity(cx, tree, elem) && help::int(tree, len).is_some_and(|n| n >= 2) {
            let text = "repeating `Vec::with_capacity` using `vec![x; n]`, which does not retain capacity";
            cx.emit(&REPEAT_CAPACITY, call, text, vec![(NOWHERE, "note: only the last `Vec` will have the capacity".into())]);
        }
        if let Some((name @ ("new" | "downgrade"), of @ ("Rc" | "Arc"), _)) = std_fn(cx, tree, elem) {
            let symbol = if name == "new" { of } else { "Weak" };
            let text = "initializing a reference-counted pointer in `vec![elem; len]`";
            cx.emit(&RC_CLONE, call, text, vec![(NOWHERE, format!("note: each element will point to the same `{symbol}` instance"))]);
        }
    }
}

fn with_capacity(cx: &mut Cx, tree: &Tree, x: Id) -> bool {
    !cx.macro_written(tree.spans[x as usize]) && matches!(std_fn(cx, tree, x), Some(("with_capacity", "Vec", _)))
}
