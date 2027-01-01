//! Spacing that reads as other code than what is written.

use std::collections::HashSet;

use ftl_syntax::Kind as K;

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, exprs, lint, syntax};

static ASSIGNMENT: Lint = lint("clippy::suspicious_assignment_formatting", Group::Suspicious);
static ELSE: Lint = lint("clippy::suspicious_else_formatting", Group::Suspicious);
static UNARY: Lint = lint("clippy::suspicious_unary_op_formatting", Group::Suspicious);

pub static RULES: &[Rule] = &[Rule { lints: &[&ASSIGNMENT, &ELSE, &UNARY], pass: Pass::Item(spacing) }];

fn spacing(cx: &mut Cx) {
    let mut seen = HashSet::new();
    for (a, x) in exprs::own_nodes(cx) {
        let ast = cx.ast(a);
        let n = ast.nodes[x as usize];
        let t = &ast.tokens;
        if cx.from_macro(a) || t.from(n.tok) != 0 {
            continue;
        }
        let all: &str = &cx.low.c.r.s.text;
        let start = |k: u32| t.start[k as usize] as usize;
        match n.kind {
            K::If => {
                let mut last = 0;
                syntax::children(ast, x, &mut |y| last = y);
                if last == 0 || !matches!(ast.nodes[last as usize].kind, K::Block | K::If) {
                    continue;
                }
                let first = syntax::first_token(ast, last);
                if first < 2 || cx.text_or(a, first - 1) != "else" || t.kind[first as usize - 2] != b'}' || t.from(first - 1) != 0 || !seen.insert((a, first)) {
                    continue;
                }
                let between = &all[start(first - 2) + 1..start(first)];
                let Some((before, after)) = between.split_once("else") else { continue };
                let Some((_, rest)) = after.split_once('\n') else { continue };
                let block = ast.nodes[last as usize].kind == K::Block;
                // Allman braces have one line break on each side.
                let allman = block && before.split_once('\n').is_some_and(|(_, b)| !b.contains('\n')) && !rest.contains('\n');
                if between.contains('/') || allman {
                    continue;
                }
                let what = if block { "{..}" } else { "if" };
                let text = format!("this is an `else {what}` but the formatting might hide it");
                let help = format!("note: to remove this lint, remove the `else` or remove the new line between `else` and `{what}`");
                cx.emit_at(&ELSE, (a, x), first - 2, text, vec![(NOWHERE, help)]);
            }
            _ => {
                // `a =- b` and `a &&! b`.
                let right = match n.kind {
                    K::Assign | K::Add | K::Sub | K::Mul | K::Div | K::Rem | K::And | K::LogicOr | K::BitAnd | K::BitOr | K::BitXor | K::Shl | K::Shr | K::Eq | K::Ne | K::Lt | K::Le | K::Gt | K::Ge => n.b,
                    _ => continue,
                };
                let unary = ast.nodes[right as usize];
                let op = match unary.kind {
                    K::Neg => "-",
                    K::Not => "!",
                    K::Deref => "*",
                    _ => continue,
                };
                if right == 0 || t.from(unary.tok) != 0 {
                    continue;
                }
                let head = &all[..start(unary.tok)];
                if !head.ends_with(|c: char| "+-*/%&|^<>=".contains(c)) {
                    continue;
                }
                if n.kind == K::Assign {
                    if head.ends_with('=') {
                        let text = format!("this looks like you are trying to use `.. {op}= ..`, but you really are doing `.. = ({op} ..)`");
                        let help = format!("note: to remove this lint, use either `{op}=` or `= {op}`");
                        cx.emit_at(&ASSIGNMENT, (a, x), unary.tok - 1, text, vec![(NOWHERE, help)]);
                    }
                    continue;
                }
                let operand = syntax::first_token(ast, unary.a);
                if !all[..start(operand)].ends_with(' ') {
                    continue;
                }
                let binary = &head[head.trim_end_matches(|c: char| "+-*/%&|^<>=".contains(c)).len()..];
                let text = format!("by not having a space between `{binary}` and `{op}` it looks like `{binary}{op}` is a single operator");
                let help = format!("help: put a space between `{binary}` and `{op}` and remove the space after `{op}`");
                cx.emit_at(&UNARY, (a, x), unary.tok - 1, text, vec![(NOWHERE, help)]);
            }
        }
    }
}
