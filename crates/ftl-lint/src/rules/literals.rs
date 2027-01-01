//! Lints on number literals: `inconsistent_digit_grouping`, `unusual_byte_groupings`, `excessive_precision`.

use ftl_syntax::Kind as K;
use ftl_syntax::lex::NUMBER;
use ftl_types::tree::{E, Tree};
use ftl_types::ty::Kind;

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint, syntax};

static INCONSISTENT: Lint = lint("clippy::inconsistent_digit_grouping", Group::Style);
static UNUSUAL_BYTES: Lint = lint("clippy::unusual_byte_groupings", Group::Style);
static EXCESSIVE_PRECISION: Lint = lint("clippy::excessive_precision", Group::Style);

pub static RULES: &[Rule] = &[
    Rule { lints: &[&INCONSISTENT, &UNUSUAL_BYTES], pass: Pass::Item(grouping) },
    Rule { lints: &[&EXCESSIVE_PRECISION], pass: Pass::Body(precision) },
];

/// A number as it is written, without the suffix, and the suffix.
struct Number<'a> {
    prefix: &'a str,
    integer: &'a str,
    fraction: Option<&'a str>,
    exponent: Option<(&'a str, &'a str)>,
    suffix: &'a str,
}

fn number<'a>(cx: &Cx<'_, 'a>, a: u32, tok: u32) -> Option<Number<'a>> {
    let t = &cx.ast(a).tokens;
    if t.kind[tok as usize] != NUMBER || t.from(tok) != 0 {
        return None;
    }
    let s = cx.low.c.r.s;
    let rest: &'a str = &s.text[t.start[tok as usize] as usize..];
    let prefix = ["0x", "0b", "0o"].iter().find(|p| rest.starts_with(**p)).map_or("", |p| &rest[..p.len()]);
    let digit = |c: char| c == '_' || if prefix == "0x" { c.is_ascii_hexdigit() } else { c.is_ascii_digit() };
    let digits = |from: usize| from + rest[from..].find(|c| !digit(c)).unwrap_or(rest.len() - from);
    let mut end = digits(prefix.len());
    let integer = &rest[prefix.len()..end];
    let (mut fraction, mut exponent) = (None, None);
    let after = |end: usize| rest.as_bytes().get(end).copied().unwrap_or(0);
    // `1.` is a float, `1..2` and `1.max(2)` are not.
    if prefix.is_empty() && after(end) == b'.' && !(after(end + 1) == b'.' || after(end + 1).is_ascii_alphabetic()) {
        let to = digits(end + 1);
        fraction = Some(&rest[end + 1..to]);
        end = to;
    }
    if prefix.is_empty() && matches!(after(end), b'e' | b'E') {
        let sign = usize::from(matches!(after(end + 1), b'+' | b'-'));
        let to = digits(end + 1 + sign);
        exponent = Some((&rest[end..end + 1], &rest[end + 1..to]));
        end = to;
    }
    let to = end + rest[end..].find(|c: char| c != '_' && !c.is_ascii_alphanumeric()).unwrap_or(rest.len() - end);
    Some(Number { prefix, integer, fraction, exponent, suffix: &rest[end..to] })
}

/// As `NumericLiteral::format` of clippy writes it.
fn written(n: &Number) -> String {
    let size = if n.prefix.is_empty() || n.prefix == "0o" { 3 } else { 4 };
    let group = |out: &mut String, input: &str, first_partial: bool, pad: bool| {
        let mut digits = input.chars().filter(|&c| c != '_').peekable();
        if let Some(sign) = digits.next_if(|&c| c == '-' || c == '+') {
            out.push(sign);
        }
        let digits: Vec<char> = digits.collect();
        let first = if first_partial && !digits.is_empty() { (digits.len() - 1) % size + 1 } else { size };
        if first_partial && pad {
            out.extend(std::iter::repeat_n('0', size - first));
        }
        for (k, c) in digits.into_iter().enumerate() {
            if k >= first && (k - first) % size == 0 {
                out.push('_');
            }
            out.push(c);
        }
    };
    let mut out = n.prefix.to_string();
    group(&mut out, n.integer, true, n.prefix == "0x");
    if let Some(f) = n.fraction {
        out.push('.');
        group(&mut out, f, false, false);
    }
    if let Some((e, digits)) = n.exponent {
        if !digits.is_empty() && digits != "0" {
            out.push_str(e);
            group(&mut out, digits, true, false);
        } else if digits == "0" && n.fraction.is_none() && n.suffix.is_empty() {
            out.push_str(".0");
        }
    }
    if !n.suffix.is_empty() {
        if out.ends_with('.') {
            out.push('0');
        }
        out.push('_');
        out.push_str(n.suffix);
    }
    out
}

/// The size of the groups, `None` without groups, or an error if they differ.
fn groups<'a>(mut parts: impl Iterator<Item = &'a str>) -> Result<Option<usize>, ()> {
    let first = parts.next().map_or(0, str::len);
    let Some(second) = parts.next().map(str::len) else { return Ok(None) };
    if parts.any(|p| p.len() != second) || first > second { Err(()) } else { Ok(Some(second)) }
}

fn grouping(cx: &mut Cx) {
    let def = cx.def(cx.d);
    if def.node == 0 || cx.from_macro(def.ast) {
        return;
    }
    let a = def.ast;
    let ast = cx.ast(a);
    let mut found = vec![];
    syntax::walk(ast, def.node, &mut |x| {
        let n = ast.nodes[x as usize];
        if n.kind == K::With && cx.low.c.r.strip(a, x).is_none() || x != def.node && super::names::is_item(n.kind) {
            return false;
        }
        if n.kind == K::Literal {
            found.push(x);
        }
        true
    });
    for x in found {
        let tok = ast.nodes[x as usize].tok;
        let Some(n) = number(cx, a, tok) else { continue };
        // The `_` before a suffix is not part of the digits.
        let integer = n.integer.strip_suffix('_').filter(|_| !n.suffix.is_empty() && n.fraction.is_none()).unwrap_or(n.integer);
        let (lint, text) = if n.prefix.is_empty() {
            let bad = match (groups(integer.split('_')), n.fraction.map(|f| (f, groups(f.trim_end_matches('_').rsplit('_'))))) {
                (Err(()), _) | (_, Some((_, Err(())))) => true,
                (Ok(Some(i)), Some((f, Ok(None)))) => f.len() > i,
                (Ok(None), Some((_, Ok(Some(f))))) => integer.len() > f,
                (Ok(Some(i)), Some((_, Ok(Some(f))))) => i != f,
                _ => false,
            };
            // Groups that are too large are another lint, which comes first.
            let large = |g: Result<Option<usize>, ()>| matches!(g, Ok(Some(s)) if s > 4);
            if !bad || large(groups(integer.split('_'))) || n.fraction.is_some_and(|f| large(groups(f.rsplit('_'))))
                // A long part without groups is `unreadable_literal`, which comes first, too.
                || std::iter::once(integer).chain(n.fraction).any(|p| !p.contains('_') && p.len() > 5) {
                continue;
            }
            (&INCONSISTENT, "digits grouped inconsistently by underscores")
        } else {
            // Binary ones are read as bit fields.
            if n.prefix == "0b" || groups(integer.split('_')).is_ok() {
                continue;
            }
            let lengths: Vec<usize> = integer.split('_').map(str::len).collect();
            if lengths == [8, 4, 4, 4, 12] {
                continue;
            }
            (&UNUSUAL_BYTES, "digits of hex, binary or octal literal not in groups of equal size")
        };
        let help = format!("help: consider: `{}`", written(&n));
        cx.emit(lint, (a, x), text, vec![(NOWHERE, help)]);
    }
}

fn precision(cx: &mut Cx, tree: &Tree) {
    for (x, e) in tree.exprs.iter().enumerate() {
        let E::Float(digits) = &e.e else { continue };
        let max = match cx.kind(e.ty) {
            Kind::Prim(16) => f32::DIGITS,
            Kind::Prim(17) => f64::DIGITS,
            _ => continue,
        } as usize;
        let (a, node) = tree.spans[x];
        if node == 0 || cx.from_macro(a) || cx.ast(a).nodes[node as usize].kind != K::Literal {
            continue;
        }
        let Some(n) = number(cx, a, cx.ast(a).nodes[node as usize].tok) else { continue };
        let text: String = digits.chars().filter(|&c| c != '_').collect();
        let text = text.trim_end_matches("f32").trim_end_matches("f64");
        let count = |s: &str| {
            s.chars().filter(|&c| c != '-' && c != '.').take_while(|&c| c != 'e' && c != 'E').fold(0, |n, c| if c == '0' && n == 0 { 0 } else { n + 1 })
        };
        let exp = text.chars().find(|&c| c == 'e' || c == 'E');
        let shown = |v: &dyn Fn(char) -> String, plain: String| exp.map_or(plain, v);
        let (whole, infinite, short) = if max == f32::DIGITS as usize {
            let Ok(v) = text.parse::<f32>() else { continue };
            (v.fract() == 0.0, v.is_infinite(), shown(&|e| if e == 'e' { format!("{v:e}") } else { format!("{v:E}") }, format!("{v}")))
        } else {
            let Ok(v) = text.parse::<f64>() else { continue };
            (v.fract() == 0.0, v.is_infinite(), shown(&|e| if e == 'e' { format!("{v:e}") } else { format!("{v:E}") }, format!("{v}")))
        };
        // Whole numbers without exponent are another lint; a long constant of its own is meant as written.
        if infinite || whole && exp.is_none() || count(text) <= max || count(&short) >= count(text) {
            continue;
        }
        let def = cx.def(cx.d);
        if count(text) >= 30 && tree.root == x as u32 && matches!(def.kind, K::Const | K::Static) {
            continue;
        }
        let mut with = Number { prefix: "", integer: &short, fraction: None, exponent: None, suffix: n.suffix };
        if let Some((mantissa, e)) = short.split_once(['e', 'E']) {
            (with.integer, with.exponent) = (mantissa, Some((if short.contains('e') { "e" } else { "E" }, e)));
        }
        if let Some((i, f)) = with.integer.split_once('.') {
            (with.integer, with.fraction) = (i, Some(f));
        }
        let help = format!("help: consider changing the type or truncating it to: `{}`", written(&with));
        cx.emit(&EXCESSIVE_PRECISION, (a, node), "float has excessive precision", vec![(NOWHERE, help)]);
    }
}
