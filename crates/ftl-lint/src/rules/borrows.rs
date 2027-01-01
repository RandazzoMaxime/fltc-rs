//! Borrows that the compiler undoes.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Tree};
use ftl_types::ty::Kind;

use crate::{Cx, Group, Lint, Pass, Rule, lint, parents};

static NEEDLESS_BORROW: Lint = lint("clippy::needless_borrow", Group::Style);

pub static RULES: &[Rule] = &[Rule { lints: &[&NEEDLESS_BORROW], pass: Pass::Body(needless_borrow) }];

/// `&x`, where `x` is a reference and what is made of both is `x` again.
fn needless_borrow(cx: &mut Cx, tree: &Tree) {
    let mut up = None;
    for (k, x) in tree.exprs.iter().enumerate() {
        let E::Ref(false, inner) = x.e else { continue };
        let at = tree.spans[k];
        // With `&mut`, too: what comes of the two is a shared reference, which `x` alone becomes as well.
        if !matches!(cx.kind(tree.exprs[inner as usize].ty), Kind::Ref(..)) || cx.from_macro(at.0) || cx.ast(at.0).nodes[at.1 as usize].kind != K::Ref {
            continue;
        }
        // The step that undoes it was not written: it has the place of the borrow.
        let up = up.get_or_insert_with(|| parents(tree));
        let p = up[k];
        if p != u32::MAX && matches!(tree.exprs[p as usize].e, E::Deref(_)) && tree.spans[p as usize] == at {
            cx.emit(&NEEDLESS_BORROW, at, "this expression creates a reference which is immediately dereferenced by the compiler", vec![]);
        }
    }
}
