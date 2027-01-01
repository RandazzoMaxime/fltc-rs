//! Signatures of functions.

use ftl_syntax::Kind as K;
use ftl_syntax::parse::qual;

use crate::{Cx, Group, Lint, Pass, Rule, lint};

static TOO_MANY_ARGUMENTS: Lint = lint("clippy::too_many_arguments", Group::Complexity);

pub static RULES: &[Rule] = &[Rule { lints: &[&TOO_MANY_ARGUMENTS], pass: Pass::Item(too_many_arguments) }];

fn too_many_arguments(cx: &mut Cx) {
    let def = cx.def(cx.d);
    if def.kind != K::Fn || cx.from_macro(def.ast) {
        return;
    }
    let parts = cx.parts(cx.d);
    // Not for those of trait impls, nor for another ABI: neither chooses its parameters.
    let parent = cx.def(def.parent);
    let trait_impl = parent.kind == K::Impl && cx.parts(def.parent)[1] != 0;
    if trait_impl || parts[5] & qual::EXTERN != 0 || parts[2] == 0 {
        return;
    }
    let ast = cx.ast(def.ast);
    let count = ast.list(parts[2]).iter().filter(|&&p| cx.low.c.r.strip(def.ast, p).is_some()).count();
    let most = cx.settings.too_many_arguments;
    if count > most {
        // From `pub`, which may be `pub(crate)`.
        let start = (def.ast, if parts[0] != 0 { parts[0] } else { def.node });
        cx.emit(&TOO_MANY_ARGUMENTS, start, format!("this function has too many arguments ({count}/{most})"), vec![]);
    }
}
