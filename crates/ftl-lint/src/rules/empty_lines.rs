//! `empty_line_after_outer_attr`: an attribute that looks as if it were about nothing.

use ftl_syntax::Kind as K;

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, around, lint};

static AFTER_ATTR: Lint = lint("clippy::empty_line_after_outer_attr", Group::Suspicious);

pub static RULES: &[Rule] = &[Rule { lints: &[&AFTER_ATTR], pass: Pass::Item(empty_lines) }];

fn empty_lines(cx: &mut Cx) {
    let def = cx.def(cx.d);
    if def.node == 0 || def.kind == K::File || cx.from_macro(def.ast) {
        return;
    }
    let ast = cx.ast(def.ast);
    let t = &ast.tokens;
    let s = cx.low.c.r.s;
    for list in around(cx, def.ast, def.node) {
        for &x in ast.list(list) {
            let open = ast.nodes[x as usize].tok as usize;
            // Only `#[..]` that was written here.
            if open == 0 || t.kind[open] != b'[' || t.kind[open - 1] != b'#' || t.from(open as u32) != 0 {
                continue;
            }
            let close = t.data[open] as usize;
            let (Some(&from), Some(&to)) = (t.start.get(close), t.start.get(close + 1)) else { continue };
            let Some(gap) = s.text.get(from as usize + 1..to as usize) else { continue };
            let lines: Vec<&str> = gap.split('\n').collect();
            if lines.len() > 2 && lines[1..lines.len() - 1].iter().any(|l| l.trim().is_empty()) && !gap.contains("/*") {
                let notes = vec![(NOWHERE, "help: if the empty line is unintentional, remove it".into())];
                cx.emit_at(&AFTER_ATTR, (def.ast, def.node), open as u32 - 1, "empty line after outer attribute", notes);
            }
        }
    }
}
