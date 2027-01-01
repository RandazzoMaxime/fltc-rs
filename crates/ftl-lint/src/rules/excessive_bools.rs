//! Structs and functions with so many `bool`s that they are mixed up.

use ftl_syntax::Kind as K;
use ftl_syntax::parse::qual;

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, attrs, lint, syntax};

static STRUCT: Lint = lint("clippy::struct_excessive_bools", Group::Pedantic);
static PARAMS: Lint = lint("clippy::fn_params_excessive_bools", Group::Pedantic);

pub static RULES: &[Rule] = &[Rule { lints: &[&STRUCT, &PARAMS], pass: Pass::Item(bools) }];

fn bools(cx: &mut Cx) {
    let def = cx.def(cx.d);
    if !matches!(def.kind, K::Struct | K::Fn) || def.node == 0 || cx.from_macro(def.ast) {
        return;
    }
    let ast = cx.ast(def.ast);
    let parts = cx.parts(cx.d);
    let start = (def.ast, if parts[0] != 0 { parts[0] } else { def.node });
    let is_bool = |t: u32| syntax::snippet(cx.low.c.r.s, def.ast, t) == "bool";
    if def.kind == K::Fn {
        let parent = cx.def(def.parent);
        let trait_impl = parent.kind == K::Impl && cx.parts(def.parent)[1] != 0;
        // A declaration without a body outside of a trait is one of an `extern` block.
        let declared = parts[4] == 0 && parent.kind != K::Trait;
        if trait_impl || declared || parts[5] & qual::EXTERN != 0 || parts[2] == 0 {
            return;
        }
        let count = ast
            .list(parts[2])
            .iter()
            .filter_map(|&p| cx.low.c.r.strip(def.ast, p))
            .filter(|&p| ast.nodes[p as usize].kind == K::Param && is_bool(ast.nodes[p as usize].b))
            .count();
        let most = cx.settings.max_fn_params_bools;
        if count > most {
            let help = "help: consider refactoring bools into two-variant enums";
            cx.emit(&PARAMS, start, format!("more than {most} bools in function parameters"), vec![(NOWHERE, help.into())]);
        }
        return;
    }
    let mut count = 0;
    syntax::walk(ast, def.node, &mut |x| {
        let n = ast.nodes[x as usize];
        if n.kind == K::Field && cx.low.c.r.strip(def.ast, x).is_some() && is_bool(n.b) {
            count += 1;
        }
        true
    });
    let most = cx.settings.max_struct_bools;
    // A representation says how the fields are laid out, which an enum may not.
    if count > most && !attrs::of(cx).iter().any(|a| a.live && a.on == def.node && a.name(cx) == "repr") {
        let help = "help: consider using a state machine or refactoring bools into two-variant enums";
        cx.emit(&STRUCT, start, format!("more than {most} bools in a struct"), vec![(NOWHERE, help.into())]);
    }
}
