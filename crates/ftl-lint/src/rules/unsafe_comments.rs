//! `unsafe` blocks and impls without a `// SAFETY:` comment.

use std::collections::HashMap;

use ftl_syntax::Kind as K;
use ftl_syntax::ast::Id;
use ftl_syntax::parse::qual;
use ftl_types::tree::Tree;

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, exprs, lint, syntax};

static UNDOCUMENTED: Lint = lint("clippy::undocumented_unsafe_blocks", Group::Restriction);

pub static RULES: &[Rule] =
    &[Rule { lints: &[&UNDOCUMENTED], pass: Pass::Item(undocumented) }, Rule { lints: &[&UNDOCUMENTED], pass: Pass::Body(in_arguments) }];

const BLOCK_HELP: &str = "help: consider adding a safety comment on the preceding line";

/// The blocks in the arguments of macros, which the definition as written does not have as expressions.
fn in_arguments(cx: &mut Cx, tree: &Tree) {
    for &(a, x) in &tree.spans {
        if !cx.from_macro(a) || !cx.by_user((a, x)) {
            continue;
        }
        let n = cx.ast(a).nodes[x as usize];
        if n.kind == K::Block && n.b != 0 && cx.text_or(a, n.b) == "unsafe" && cx.by_user((a, x)) {
            let s = cx.low.c.r.s;
            let start = s.token_at(a, n.b);
            if !commented(&s.text, start as usize) {
                cx.emit_shown(&UNDOCUMENTED, (a, x), (u32::MAX, start), "unsafe block missing a safety comment", vec![(NOWHERE, BLOCK_HELP.into())]);
            }
        }
    }
}

/// Whether the comment above the line of `at`, or at the end of the line before it, says `SAFETY:`. Lines
/// that are empty or an attribute are passed over.
fn commented(text: &str, at: usize) -> bool {
    let says = |s: &str| s.to_ascii_uppercase().contains("SAFETY:");
    let end = text[..at].rfind('\n').map_or(0, |k| k + 1);
    let mut lines = text[..end]
        .split_terminator('\n')
        .rev()
        .map(str::trim)
        .filter(|l| !(l.is_empty() || (l.starts_with("#[") || l.starts_with("#![")) && l.ends_with(']')));
    let Some(mut line) = lines.next() else { return false };
    if line.starts_with("//") {
        let mut code = false;
        loop {
            if line.strip_prefix("///").or_else(|| line.strip_prefix("//!")).is_some_and(|d| d.trim_start().starts_with("```")) {
                code = !code;
            }
            if !code && says(line) {
                return true;
            }
            match lines.next() {
                Some(next) if next.starts_with("//") => line = next,
                _ => return false,
            }
        }
    }
    if let Some(mark) = [line.find("//"), line.find("/*")].into_iter().flatten().min()
        && line[mark + 2..].trim_start().get(..7).is_some_and(|s| s.eq_ignore_ascii_case("SAFETY:"))
    {
        return true;
    }
    // A block comment that ends on the line above.
    if !line.ends_with("*/") {
        return false;
    }
    let mut comment = line.to_string();
    while !line.contains("/*") {
        let Some(next) = lines.next() else { return false };
        line = next;
        comment.push_str(line);
    }
    line.starts_with("/*") && says(&comment)
}

fn undocumented(cx: &mut Cx) {
    let def = cx.def(cx.d);
    let nodes = exprs::own_nodes(cx);
    let s = cx.low.c.r.s;
    if def.kind == K::Impl && !nodes.is_empty() {
        let parts = cx.parts(cx.d);
        let ast = cx.ast(def.ast);
        let mut tok = ast.nodes[def.node as usize].tok;
        while tok > 0 && cx.text_or(def.ast, tok) != "unsafe" && matches!(cx.text_or(def.ast, tok), "impl" | "default") {
            tok -= 1;
        }
        if parts[4] & qual::UNSAFE != 0 && parts[1] != 0 && cx.text_or(def.ast, tok) == "unsafe" {
            let start = s.token_at(def.ast, tok);
            if !commented(&s.text, start as usize) {
                let help = "help: consider adding a safety comment on the preceding line";
                cx.emit_shown(&UNDOCUMENTED, (def.ast, def.node), (u32::MAX, start), "unsafe impl missing a safety comment", vec![(NOWHERE, help.into())]);
            }
        }
    }
    let mut parents: HashMap<Id, Id> = HashMap::new();
    let mut blocks = vec![];
    for &(a, x) in &nodes {
        let ast = cx.ast(a);
        syntax::children(ast, x, &mut |y| _ = parents.insert(y, x));
        let n = ast.nodes[x as usize];
        if n.kind == K::Block && n.b != 0 && cx.text_or(a, n.b) == "unsafe" {
            blocks.push((a, x, n.b));
        }
    }
    for (a, x, keyword) in blocks {
        let ast = cx.ast(a);
        let start = s.token_at(a, keyword) as usize;
        let after = s.text[start + "unsafe".len()..].trim_start().strip_prefix('{').map(str::trim_start);
        let inside = after.and_then(|a| a.strip_prefix("//").or_else(|| a.strip_prefix("/*")));
        if commented(&s.text, start) || inside.is_some_and(|c| c.trim_start().to_ascii_uppercase().starts_with("SAFETY:")) {
            continue;
        }
        // The statement, the `let` or the constant that the block is a part of may have the comment.
        let mut at = x;
        let above = loop {
            let Some(&up) = parents.get(&at) else { break None };
            let up_node = ast.nodes[up as usize];
            match up_node.kind {
                K::Let | K::Assign | K::Const | K::Static => break Some(up),
                // A statement of its own, the value of a block or the body of an arm.
                K::Block | K::Arm | K::Fn => {
                    let branches = matches!(ast.nodes[at as usize].kind, K::If | K::Loop | K::While | K::For | K::Match);
                    break (at != x && !branches || at == x && up_node.kind == K::Arm).then_some(at);
                }
                _ => at = up,
            }
        };
        if let Some(above) = above {
            let mut first = u32::MAX;
            syntax::walk(ast, above, &mut |y| {
                first = first.min(ast.nodes[y as usize].tok);
                true
            });
            if commented(&s.text, s.token_at(a, first) as usize) {
                continue;
            }
        }
        cx.emit_shown(&UNDOCUMENTED, (a, x), (u32::MAX, start as u32), "unsafe block missing a safety comment", vec![(NOWHERE, BLOCK_HELP.into())]);
    }
}
