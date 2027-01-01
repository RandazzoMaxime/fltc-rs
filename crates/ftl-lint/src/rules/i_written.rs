//! `double_parens` and `mixed_case_hex_literals`: what only the text shows.

use ftl_syntax::Kind as K;

use super::bcommon::body_nodes;
use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static PARENS: Lint = lint("clippy::double_parens", Group::Complexity);
static HEX: Lint = lint("clippy::mixed_case_hex_literals", Group::Style);

pub static RULES: &[Rule] = &[Rule { lints: &[&PARENS, &HEX], pass: Pass::Item(written) }];

/// Both cases among the digits of `0x..`, without the suffix.
fn mixed(text: &str) -> bool {
    let Some(mut digits) = text.strip_prefix("0x") else { return false };
    if let Some(at) = digits.find(['i', 'u']) {
        digits = &digits[..at];
    }
    digits.bytes().any(|c| c.is_ascii_lowercase()) && digits.bytes().any(|c| c.is_ascii_uppercase())
}

fn written(cx: &mut Cx) {
    let Some((a, nodes)) = body_nodes(cx) else { return };
    let ast = cx.ast(a);
    let t = &ast.tokens;
    let s = cx.low.c.r.s;
    for x in nodes {
        let n = ast.nodes[x as usize];
        if t.from(n.tok) != 0 {
            continue;
        }
        let tok = n.tok as usize;
        if n.kind == K::Paren && tok > 0 && t.kind.get(tok) == Some(&b'(') {
            let close = t.data[tok] as usize;
            let twice = t.kind[tok - 1] == b'(' && t.data[tok - 1] as usize == close + 1;
            if twice || ast.nodes[n.a as usize].kind == K::TupleExpr {
                let help = "help: remove them";
                cx.emit(&PARENS, (a, x), "unnecessary parentheses", vec![(NOWHERE, help.into())]);
            }
        } else if n.kind == K::Literal {
            let end = s.text[t.start[tok] as usize..].find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(0);
            if mixed(&s.text[t.start[tok] as usize..][..end]) {
                cx.emit(&HEX, (a, x), "inconsistent casing in hexadecimal literal", vec![]);
            }
        }
    }
}
