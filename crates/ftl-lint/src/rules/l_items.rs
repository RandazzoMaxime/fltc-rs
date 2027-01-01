//! `infallible_try_from`, `items_after_test_module` and `just_underscores_and_digits`.

use ftl_syntax::Kind as K;
use ftl_syntax::ast::Id;
use ftl_types::ty::Kind;

use crate::rules::names::is_item;
use crate::{Cx, Group, Lint, Pass, Rule, lint, syntax};

static TRY_FROM: Lint = lint("clippy::infallible_try_from", Group::Suspicious);
static AFTER_TESTS: Lint = lint("clippy::items_after_test_module", Group::Style);
static DIGITS: Lint = lint("clippy::just_underscores_and_digits", Group::Style);

pub static RULES: &[Rule] = &[
    Rule { lints: &[&TRY_FROM], pass: Pass::Item(try_from) },
    Rule { lints: &[&AFTER_TESTS], pass: Pass::Item(after_tests) },
    Rule { lints: &[&DIGITS], pass: Pass::Item(digits) },
];

fn try_from(cx: &mut Cx) {
    let def = cx.def(cx.d);
    if def.kind != K::Impl || def.node == 0 || cx.derived(def.ast) {
        return;
    }
    let Some((tr, _)) = cx.low.c.implementation(cx.d).of else { return };
    if cx.name(tr) != "TryFrom" || cx.crate_of(tr) != "core" {
        return;
    }
    let method = cx.defs().find(|&d| cx.def(d).parent == cx.d && cx.def(d).kind == K::Fn && cx.name(d) == "try_from");
    let Some(method) = method else { return };
    // The error as the method returns it, which is the associated type.
    let ret = cx.low.c.sig(method).ret;
    let Kind::Adt(result, args) = cx.kind(ret) else { return };
    if cx.name(result) != "Result" || cx.crate_of(result) != "core" {
        return;
    }
    let Some(&error) = cx.low.c.t.get(args).get(1) else { return };
    let never = match cx.kind(error) {
        Kind::Never => true,
        Kind::Adt(e, _) => cx.name(e) == "Infallible" && cx.crate_of(e) == "core",
        _ => false,
    };
    if never {
        cx.emit(&TRY_FROM, (def.ast, def.node), "infallible TryFrom impl; consider implementing From instead", vec![]);
    }
}

/// The items of the crate root or of a module, as written and in order.
fn items_of(cx: &Cx) -> Vec<(u32, Id)> {
    let def = cx.def(cx.d);
    let of_file = |a: u32| {
        let ast = cx.ast(a);
        let root = ast.nodes[ast.root as usize];
        let file = if root.kind == K::With { root.b } else { ast.root };
        let mut out = vec![];
        syntax::children(ast, file, &mut |y| out.push((a, y)));
        out
    };
    if def.node == 0 || def.kind == K::File {
        return of_file(def.ast);
    }
    if def.kind != K::Mod {
        return vec![];
    }
    if let Some(&file) = cx.low.c.r.s.inside.get(&(def.ast, def.node)) {
        return of_file(file);
    }
    let mut out = vec![];
    syntax::children(cx.ast(def.ast), def.node, &mut |y| out.push((def.ast, y)));
    out
}

/// `#[cfg(test)] mod name { .. }`: the node of the module.
fn test_module(cx: &Cx, a: u32, x: Id) -> Option<Id> {
    let ast = cx.ast(a);
    let (mut x, mut test) = (x, false);
    while ast.nodes[x as usize].kind == K::With {
        for &attr in ast.list(ast.nodes[x as usize].a) {
            let tok = ast.nodes[attr as usize].tok;
            // From the `#` or the `[` on.
            test |= (tok..tok + 3).any(|t| cx.text_or(a, t) == "cfg" && cx.text_or(a, t + 2) == "test");
        }
        x = ast.nodes[x as usize].b;
    }
    // `mod name;` is not what is looked for.
    let inline = || ast.tokens.kind.iter().skip(syntax::first_token(ast, x) as usize).find(|&&k| k == b'{' || k == b';') == Some(&b'{');
    (test && ast.nodes[x as usize].kind == K::Mod && inline()).then_some(x)
}

fn after_tests(cx: &mut Cx) {
    if !cx.low.c.r.s.crates[cx.krate() as usize].unit.test {
        return;
    }
    let items = items_of(cx);
    let found = items.iter().enumerate().find_map(|(k, &(a, x))| Some((k, a, test_module(cx, a, x)?)));
    let Some((k, a, module)) = found else { return };
    if cx.from_macro(a) {
        return;
    }
    let mut after = 0;
    for &(a, x) in &items[k + 1..] {
        let Some(x) = cx.low.c.r.strip(a, x) else { continue };
        let ast = cx.ast(a);
        if matches!(ast.nodes[x as usize].kind, K::Mod | K::MacroCall) || cx.from_macro(a) {
            return;
        }
        after += 1;
    }
    if after > 0 {
        let tok = syntax::first_token(cx.ast(a), module);
        cx.emit_at(&AFTER_TESTS, (a, module), tok, "items after a test module", vec![]);
    }
}

fn digits(cx: &mut Cx) {
    let def = cx.def(cx.d);
    if def.node == 0 || def.kind == K::Mod || def.kind == K::File || cx.from_macro(def.ast) {
        return;
    }
    let ast = cx.ast(def.ast);
    let mut found = vec![];
    syntax::walk(ast, def.node, &mut |x| {
        let n = ast.nodes[x as usize];
        if x != def.node && is_item(n.kind) {
            return false;
        }
        if n.kind == K::Bind {
            let name = cx.text_or(def.ast, n.tok);
            if !name.is_empty() && name.chars().all(|c| c == '_' || c.is_ascii_digit()) {
                found.push(x);
            }
        }
        true
    });
    for x in found {
        cx.emit(&DIGITS, (def.ast, x), "consider choosing a more descriptive name", vec![]);
    }
}
