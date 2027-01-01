//! Characters of text that are not ASCII or not seen, and floats that are not what is written.

use ftl_syntax::Kind as K;
use ftl_syntax::lex::{NUMBER, TEXT};
use ftl_types::tree::Tree;
use ftl_types::ty::Kind;

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static INVISIBLE: Lint = lint("clippy::invisible_characters", Group::Correctness);
static NON_ASCII: Lint = lint("clippy::non_ascii_literal", Group::Restriction);
static LOSSY: Lint = lint("clippy::lossy_float_literal", Group::Restriction);

pub static RULES: &[Rule] = &[Rule { lints: &[&INVISIBLE, &NON_ASCII, &LOSSY], pass: Pass::Body(literals) }];

fn literals(cx: &mut Cx, tree: &Tree) {
    if cx.derived(cx.def(cx.d).ast) {
        return;
    }
    let mut seen = std::collections::HashSet::new();
    for (k, x) in tree.exprs.iter().enumerate() {
        let at = tree.spans[k];
        let ast = cx.ast(at.0);
        let n = ast.nodes[at.1 as usize];
        if n.kind != K::Literal || !cx.by_user(at) {
            continue;
        }
        let s = cx.low.c.r.s;
        let (kind, start) = (ast.tokens.kind[n.tok as usize], s.token_at(at.0, n.tok));
        if !seen.insert(start) {
            continue;
        }
        let text = s.token_text(at.0, n.tok);
        if kind == TEXT && !text.is_ascii() && !text.starts_with('b') {
            let raw = text.starts_with('r');
            if text.contains(['\u{200B}', '\u{ad}', '\u{2060}']) {
                let help = if raw { "help: use a normal string literal instead of a raw one to escape the character" } else { "help: consider replacing the string" };
                cx.emit(&INVISIBLE, at, "invisible character detected", vec![(NOWHERE, help.into())]);
            }
            let help = if raw { "help: use a normal string literal instead of a raw one to escape the character" } else { "help: consider replacing the string" };
            cx.emit(&NON_ASCII, at, "literal non-ASCII character detected", vec![(NOWHERE, help.into())]);
        } else if kind == NUMBER && lossy(cx, x.ty, text) {
            let help = vec![(NOWHERE, "help: consider changing the type or replacing it".to_string())];
            cx.emit(&LOSSY, at, "literal cannot be represented as the underlying type without loss of precision", help);
        }
    }
}

/// Whether a whole number written as a float is another one in the type.
fn lossy(cx: &Cx, ty: ftl_types::ty::Ty, text: &str) -> bool {
    let size = match cx.kind(ty) {
        Kind::Prim(p) => ftl_resolve::PRIMITIVES[p as usize],
        _ => return false,
    };
    let digits: String = text.chars().filter(|&c| c != '_').collect();
    let digits = digits.strip_suffix("f32").or_else(|| digits.strip_suffix("f64")).unwrap_or(&digits);
    if digits.contains(['e', 'E', 'x', 'o', 'b']) {
        return false;
    }
    let value = match size {
        "f32" => digits.parse::<f32>().ok().filter(|v| v.fract() == 0.0 && v.is_finite()).map(|v| v.to_string()),
        "f64" => digits.parse::<f64>().ok().filter(|v| v.fract() == 0.0 && v.is_finite()).map(|v| v.to_string()),
        _ => None,
    };
    let whole = digits.split('.').next().unwrap_or("");
    value.is_some_and(|v| v != whole)
}
