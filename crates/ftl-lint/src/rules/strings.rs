//! Ways with strings that there are clearer ones for.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::Kind;

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, exprs, lint, parents};

static ADD: Lint = lint("clippy::string_add", Group::Restriction);
static ADD_ASSIGN: Lint = lint("clippy::string_add_assign", Group::Pedantic);
static SLICE: Lint = lint("clippy::string_slice", Group::Restriction);
static TO_STRING: Lint = lint("clippy::str_to_string", Group::Restriction);

pub static RULES: &[Rule] = &[Rule { lints: &[&ADD, &ADD_ASSIGN, &SLICE, &TO_STRING], pass: Pass::Body(strings) }];

fn strings(cx: &mut Cx, tree: &Tree) {
    if cx.derived(cx.def(cx.d).ast) {
        return;
    }
    to_string(cx, tree);
    let written = exprs::written(tree);
    let mut up = None;
    // Whether any step at a node is a `String`: with adjustments there are several.
    let strings: std::collections::HashSet<(u32, u32)> =
        tree.exprs.iter().zip(&tree.spans).filter(|(e, _)| matches!(cx.adt(e.ty), Some(("String", "alloc")))).map(|p| *p.1).collect();
    // The type of what is written at a node.
    let type_of = |at: (u32, u32)| written.get(&at).map(|&x| tree.exprs[x as usize].ty);
    for (&at, &x) in &written {
        if !cx.by_user(at) {
            continue;
        }
        let n = cx.ast(at.0).nodes[at.1 as usize];
            match n.kind {
            K::Add if strings.contains(&at) => {
                // `x = x + y` is for the other lint, if it is asked for.
                let up = up.get_or_insert_with(|| parents(tree));
                if cx.wants(&ADD_ASSIGN, at) && assigned(cx, tree, up, x, at.0, n.a) {
                    continue;
                }
                let shown = exprs::start(cx, at.0, at.1);
                cx.emit_shown(&ADD, at, shown, "you added something to a string. Consider using `String::push_str()` instead", vec![]);
            }
            K::Assign => {
                let right = cx.ast(at.0).nodes[n.b as usize];
                if right.kind == K::Add && type_of((at.0, n.a)).is_some_and(|t| matches!(cx.adt(t), Some(("String", "alloc")))) && exprs::same_text(cx, at.0, n.a, right.a) {
                    cx.emit(&ADD_ASSIGN, at, "you assigned the result of adding something to this string. Consider using `String::push_str()` instead", vec![]);
                }
            }
            K::Index => {
                let Some(t) = type_of((at.0, n.a)) else { continue };
                let t = cx.peel(t);
                if matches!(cx.kind(t), Kind::Prim(2)) || matches!(cx.adt(t), Some(("String", "alloc"))) {
                    let shown = exprs::start(cx, at.0, at.1);
                    cx.emit_shown(&SLICE, at, shown, "indexing into a string may panic if the index is within a UTF-8 character", vec![]);
                }
            }
            _ => {}
        }
    }
}

/// `to_string` of a `str`, called or handed on.
fn to_string(cx: &mut Cx, tree: &Tree) {
    let mut up = None;
    for (k, x) in tree.exprs.iter().enumerate() {
        let at = tree.spans[k];
        if !matches!(x.e, E::Fn) || !cx.by_user(at) {
            continue;
        }
        let Kind::FnDef(d, args) = cx.kind(x.ty) else { continue };
        if cx.name(d) != "to_string" || !matches!(cx.crate_of(d), "alloc" | "std") {
            continue;
        }
        let Some(&this) = cx.low.c.t.get(args).first() else { continue };
        if !matches!(cx.kind(this), Kind::Prim(2)) {
            continue;
        }
        let ast = cx.ast(at.0);
        let n = ast.nodes[at.1 as usize];
        if n.kind == K::Method {
            // What is a `str` in place, as `s[..2]`, is not a `&str` as written.
            let written = ast.nodes[n.a as usize];
            let sliced = written.kind == K::Index && matches!(ast.nodes[written.b as usize].kind, K::Range | K::RangeInclusive);
            if sliced || written.kind == K::Deref {
                continue;
            }
            let shown = exprs::start(cx, at.0, at.1);
            cx.emit_shown(&TO_STRING, at, shown, "`to_string()` called on a `&str`", vec![(NOWHERE, "help: try".into())]);
        } else {
            let up = up.get_or_insert_with(|| parents(tree));
            if matches!(tree.exprs.get(up[k] as usize).map(|p| &p.e), Some(E::Call(f, _) | E::CallTrait(_, f, _)) if *f != k as Id) {
                cx.emit(&TO_STRING, at, "`ToString::to_string` used as `&str` to `String` converter", vec![(NOWHERE, "help: try".into())]);
            }
        }
    }
}

/// Whether the sum is written back to its left side.
fn assigned(cx: &Cx, tree: &Tree, up: &[Id], sum: Id, a: u32, left: u32) -> bool {
    let mut x = up[sum as usize];
    while x != Id::MAX {
        let at = tree.spans[x as usize];
        if at.0 == a && cx.ast(a).nodes[at.1 as usize].kind == K::Assign {
            return exprs::same_text(cx, a, cx.ast(a).nodes[at.1 as usize].a, left);
        }
        if !matches!(tree.exprs[x as usize].e, E::Coerce(_)) {
            break;
        }
        x = up[x as usize];
    }
    false
}
