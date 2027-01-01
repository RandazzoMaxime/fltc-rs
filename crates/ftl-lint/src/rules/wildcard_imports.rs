//! `use` of all that a module or an enum has.

use ftl_syntax::ast::Id;

use super::imports::uses_of;
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static WILDCARD: Lint = lint("clippy::wildcard_imports", Group::Pedantic);
static ENUM_GLOB: Lint = lint("clippy::enum_glob_use", Group::Pedantic);

pub static RULES: &[Rule] = &[Rule { lints: &[&WILDCARD, &ENUM_GLOB], pass: Pass::Item(wildcards) }];

fn wildcards(cx: &mut Cx) {
    let def = cx.def(cx.d);
    // A crate built for its tests is not looked at, as in clippy.
    if cx.low.c.r.s.crates[cx.krate() as usize].unit.test || cx.from_macro(def.ast) {
        return;
    }
    for (a, x) in uses_of(cx, cx.d) {
        let ast = cx.ast(a);
        let parts = ast.list(ast.nodes[x as usize].a);
        // What others can name is part of the interface.
        if parts[0] != 0 && !cx.settings.wildcard_imports_all {
            let v = ast.nodes[parts[0] as usize];
            if v.a == 0 || cx.text_or(a, v.a + 1) != "self" {
                continue;
            }
        }
        if cx.from_macro(a) {
            continue;
        }
        tree(cx, a, x, parts[1], &mut vec![]);
    }
}

fn tree<'a>(cx: &mut Cx<'_, 'a>, a: u32, item: Id, x: Id, path: &mut Vec<&'a str>) {
    let ast = cx.ast(a);
    let n = ast.nodes[x as usize];
    let before = path.len();
    let mut start = n.tok;
    if n.a != 0 {
        let p = ast.nodes[n.a as usize];
        for (k, &segment) in ast.list(p.a).iter().enumerate() {
            let tok = ast.nodes[segment as usize].tok;
            if k == 0 {
                start = tok;
            }
            path.push(cx.text_or(a, tok));
        }
    }
    if n.b != 0 {
        for &y in ast.list(n.b) {
            tree(cx, a, item, y, path);
        }
    } else if ast.tokens.kind[n.tok as usize] == b'*' {
        glob(cx, a, item, start, path);
    }
    path.truncate(before);
}

fn glob(cx: &mut Cx, a: u32, item: Id, start: u32, path: &[&str]) {
    if !cx.settings.wildcard_imports_all {
        let test_super = path == ["super"] && cx.in_test_at(a, item);
        let allowed = path.iter().any(|s| s.contains("prelude") || cx.settings.allowed_wildcard_imports.iter().any(|w| w == s));
        if allowed || test_super {
            return;
        }
    }
    // Modules are written in small letters, enums are not.
    let of_enum = path.last().is_some_and(|s| s.starts_with(char::is_uppercase));
    let at = (u32::MAX, cx.low.c.r.s.token_at(a, start));
    let help = vec![(NOWHERE, "help: try".to_string())];
    if of_enum {
        cx.emit_shown(&ENUM_GLOB, (a, item), at, "usage of wildcard import for enum variants", help);
    } else {
        cx.emit_shown(&WILDCARD, (a, item), at, "usage of wildcard import", help);
    }
}
