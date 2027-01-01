//! What may stop the program, for code that may not.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::Kind;

use crate::{Cx, Group, Lint, MethodOf, NOWHERE, Pass, Rule, lint};

static UNWRAP: Lint = lint("clippy::unwrap_used", Group::Restriction);
static EXPECT: Lint = lint("clippy::expect_used", Group::Restriction);
static INDEXING: Lint = lint("clippy::indexing_slicing", Group::Restriction);

pub static RULES: &[Rule] = &[Rule { lints: &[&UNWRAP, &EXPECT, &INDEXING], pass: Pass::Body(panics) }];

fn panics(cx: &mut Cx, tree: &Tree) {
    let mut test = None;
    for (k, x) in tree.exprs.iter().enumerate() {
        let at = tree.spans[k];
        if cx.from_macro(at.0) {
            continue;
        }
        match x.e {
            E::Call(f, _) => {
                let Some(d) = cx.called(tree, f) else { continue };
                let name = cx.name(d);
                let lint = match name {
                    "unwrap" | "unwrap_err" => &UNWRAP,
                    "expect" | "expect_err" => &EXPECT,
                    _ => continue,
                };
                let Some(MethodOf::Type(this)) = cx.method_of(d) else { continue };
                let Some((of @ ("Option" | "Result"), "core")) = cx.adt(this) else { continue };
                let allowed = if std::ptr::eq(lint, &UNWRAP) { cx.settings.unwrap_in_tests } else { cx.settings.expect_in_tests };
                if allowed && *test.get_or_insert_with(|| cx.in_test()) || !cx.wants(lint, at) {
                    continue;
                }
                let what = if of == "Option" { "an `Option`" } else { "a `Result`" };
                cx.emit(lint, at, format!("used `{name}()` on {what} value"), vec![]);
            }
            E::Index(base, index) | E::OverIndex(base, index) => {
                if cx.ast(at.0).nodes[at.1 as usize].kind != K::Index || !cx.wants(&INDEXING, at) {
                    continue;
                }
                if cx.settings.indexing_in_tests && *test.get_or_insert_with(|| cx.in_test()) {
                    continue;
                }
                indexing(cx, tree, at, base, index, matches!(x.e, E::OverIndex(..)));
            }
            _ => {}
        }
    }
}

fn number(tree: &Tree, x: Id) -> Option<u128> {
    match tree.exprs[x as usize].e {
        E::Int(n) => Some(n.get()),
        E::Ref(_, y) | E::Coerce(y) => number(tree, y),
        _ => None,
    }
}

fn indexing(cx: &mut Cx, tree: &Tree, at: (u32, u32), base: Id, index: Id, over: bool) {
    let mut of = tree.exprs[base as usize].ty;
    // `OverIndex` has a reference to the value and to the index.
    of = cx.peel(of);
    let size = match cx.kind(of) {
        Kind::Array(_, n) => match cx.kind(n) {
            Kind::Const(n) => Some(n as u128),
            _ => None,
        },
        Kind::Slice(_) => None,
        Kind::Prim(2) => None,
        _ if over && matches!(cx.adt(of), Some(("Vec" | "String" | "VecDeque", "alloc"))) => None,
        // What maps and others do with an index is theirs.
        _ => return,
    };
    let mut at_index = tree.exprs[index as usize].ty;
    at_index = cx.peel(at_index);
    let range = matches!(cx.adt(at_index), Some((n, "core")) if n.starts_with("Range"));
    let help = if range {
        let mut x = index;
        while let E::Ref(_, y) = tree.exprs[x as usize].e {
            x = y;
        }
        let E::Adt(_, ref fields, _) = tree.exprs[x as usize].e else { return };
        let bounds: Vec<Option<u128>> = fields.iter().map(|f| number(tree, f.1)).collect();
        if fields.is_empty() || size.is_some_and(|n| bounds.iter().all(|b| b.is_some_and(|b| b <= n))) {
            return;
        }
        "help: consider using `.get(n..m)` or `.get_mut(n..m)` instead"
    } else {
        // A constant index of an array is checked by the compiler.
        if size.is_some() && (number(tree, index).is_some() || matches!(tree.exprs[index as usize].e, E::Const(..) | E::Ahead(_))) {
            return;
        }
        "help: consider using `.get(n)` or `.get_mut(n)` instead"
    };
    let text = if range { "slicing may panic" } else { "indexing may panic" };
    cx.emit(&INDEXING, at, text, vec![(NOWHERE, help.into())]);
}
