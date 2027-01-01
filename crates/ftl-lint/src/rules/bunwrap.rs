//! `unwrap` where a test just said which variant it is.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};

use super::bcommon::{node, place, within};
use crate::{Cx, Group, Lint, MethodOf, Pass, Rule, lint, parents, syntax};

static UNNECESSARY: Lint = lint("clippy::unnecessary_unwrap", Group::Complexity);
static PANICKING: Lint = lint("clippy::panicking_unwrap", Group::Correctness);

pub static RULES: &[Rule] = &[Rule { lints: &[&UNNECESSARY, &PANICKING], pass: Pass::Body(unwrap) }];

/// The name of a method of `Option` or `Result` that is called, and its receiver.
fn method<'a>(cx: &mut Cx<'_, 'a>, tree: &Tree, x: Id) -> Option<(&'a str, Id, &'a str)> {
    let E::Call(f, ref args) = tree.exprs[x as usize].e else { return None };
    let (first, d) = (*args.first()?, cx.called(tree, f)?);
    if node(cx, tree, x).1.kind != K::Method {
        return None;
    }
    let Some(MethodOf::Type(this)) = cx.method_of(d) else { return None };
    let Some((of @ ("Option" | "Result"), "core")) = cx.adt(this) else { return None };
    Some((cx.name(d), first, of))
}

/// What is tested: the place, whether it is `Some` or `Ok` if the whole is true, and how.
struct Check {
    place: (u32, Vec<u32>),
    happy: bool,
    name: &'static str,
}

/// The tests that hold if `cond` is `!negated`.
fn checks(cx: &mut Cx, tree: &Tree, cond: Id, negated: bool, out: &mut Vec<Check>) {
    match tree.exprs[cond as usize].e {
        E::And(a, b) if !negated => {
            checks(cx, tree, a, negated, out);
            checks(cx, tree, b, negated, out);
        }
        E::Or(a, b) if negated => {
            checks(cx, tree, a, negated, out);
            checks(cx, tree, b, negated, out);
        }
        E::Not(a) => checks(cx, tree, a, !negated, out),
        _ => {
            let Some((name, on, _)) = method(cx, tree, cond) else { return };
            let (name, happy) = match name {
                "is_some" => ("is_some", true),
                "is_none" => ("is_none", false),
                "is_ok" => ("is_ok", true),
                "is_err" => ("is_err", false),
                _ => return,
            };
            if let Some(place) = place(tree, on) {
                out.push(Check { place, happy: happy != negated, name });
            }
        }
    }
}

/// Whether the variant may be another one in what is under `root`.
fn changed(cx: &mut Cx, tree: &Tree, up: &[Id], root: Id, local: u32) -> bool {
    (0..tree.exprs.len() as Id).any(|k| {
        let target = match tree.exprs[k as usize].e {
            E::Assign(to, _) | E::AssignOp(_, to, _) => to,
            E::Ref(true, y) | E::Raw(true, y) => {
                let outer = up[k as usize];
                // `as_mut` cannot change the variant.
                if outer != Id::MAX && method(cx, tree, outer).is_some_and(|m| m.0 == "as_mut") {
                    return false;
                }
                y
            }
            // What a closure does with it is not looked into.
            E::Closure(_) => return within(up, k, root),
            _ => return false,
        };
        place(tree, target).is_some_and(|p| p.0 == local) && within(up, k, root)
    })
}

fn unwrap(cx: &mut Cx, tree: &Tree) {
    let mut up = None;
    let mut seen = std::collections::HashSet::new();
    // What is around comes after what is in it.
    for k in (0..tree.exprs.len() as Id).rev() {
        let E::If(cond, then, other) = tree.exprs[k as usize].e else { continue };
        if cx.from_macro(tree.spans[k as usize].0) || node(cx, tree, k).1.kind != K::If {
            continue;
        }
        for (branch, negated) in [(Some(then), false), (other, true)] {
            let Some(branch) = branch else { continue };
            let mut tests = vec![];
            checks(cx, tree, cond, negated, &mut tests);
            if tests.is_empty() {
                continue;
            }
            let up = up.get_or_insert_with(|| parents(tree));
            for test in tests {
                if changed(cx, tree, up, cond, test.place.0) || changed(cx, tree, up, branch, test.place.0) {
                    continue;
                }
                for call in 0..tree.exprs.len() as Id {
                    if !within(up, call, branch) || seen.contains(&call) {
                        continue;
                    }
                    let Some((name, mut on, _)) = method(cx, tree, call) else { continue };
                    if !matches!(name, "unwrap" | "expect" | "unwrap_err") {
                        continue;
                    }
                    if let Some(("as_ref" | "as_mut", inner, _)) = method(cx, tree, on) {
                        on = inner;
                    }
                    let (a, on_node) = tree.spans[on as usize];
                    // Arguments of a macro are written here, too.
                    let tok = cx.ast(a).nodes[on_node as usize].tok;
                    if cx.from_macro(a) && cx.ast(a).tokens.from(tok) != 0 || place(tree, on).as_ref() != Some(&test.place) {
                        continue;
                    }
                    seen.insert(call);
                    // From the start of the receiver, which is where the call starts.
                    let (b, whole) = tree.spans[call as usize];
                    let mut receiver = cx.ast(b).nodes[whole as usize].a;
                    // Within a macro, the place of a method is its name.
                    while cx.ast(b).nodes[receiver as usize].kind == K::Method {
                        receiver = cx.ast(b).nodes[receiver as usize].a;
                    }
                    let at = (b, receiver);
                    if (name != "unwrap_err") == test.happy {
                        let text = syntax::snippet(cx.low.c.r.s, a, on_node).trim_start_matches('&');
                        let text = format!("called `{name}` on `{text}` after checking its variant with `{}`", test.name);
                        cx.emit(&UNNECESSARY, at, text, vec![]);
                    } else {
                        cx.emit(&PANICKING, at, format!("this call to `{name}()` will always panic"), vec![]);
                    }
                }
            }
        }
    }
}
