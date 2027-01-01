//! Numbers that are not all ordered.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Tree};
use ftl_types::ty::Kind;

use crate::{Cx, Group, Lint, Pass, Rule, lint};

static NEG_CMP: Lint = lint("clippy::neg_cmp_op_on_partial_ord", Group::Complexity);

pub static RULES: &[Rule] = &[Rule { lints: &[&NEG_CMP], pass: Pass::Body(neg_cmp) }];

fn neg_cmp(cx: &mut Cx, tree: &Tree) {
    for (k, x) in tree.exprs.iter().enumerate() {
        let E::Not(inner) = x.e else { continue };
        let E::Bin(op, left, _) = tree.exprs[inner as usize].e else { continue };
        let at = tree.spans[k];
        let ty = cx.peel(tree.exprs[left as usize].ty);
        // `f32` and `f64`, and the others of that kind.
        let float = matches!(cx.kind(ty), Kind::Prim(p) if ftl_resolve::PRIMITIVES[p as usize].starts_with('f'));
        if float && matches!(op, K::Lt | K::Le | K::Gt | K::Ge) && !cx.from_macro(at.0) && cx.ast(at.0).nodes[at.1 as usize].kind == K::Not {
            let text = "the use of negated comparison operators on partially ordered types produces code that is hard to read and refactor, please consider using the `partial_cmp` method instead, to make it clear that the two values could be incomparable";
            cx.emit(&NEG_CMP, at, text, vec![]);
        }
    }
}
