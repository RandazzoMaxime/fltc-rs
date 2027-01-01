//! How numbers are written: their suffixes and the groups of their digits.

use ftl_syntax::Kind as K;
use ftl_syntax::lex::NUMBER;
use ftl_types::tree::Tree;

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, exprs, lint};

static SEPARATED: Lint = lint("clippy::separated_literal_suffix", Group::Restriction);
static UNSEPARATED: Lint = lint("clippy::unseparated_literal_suffix", Group::Restriction);
static UNREADABLE: Lint = lint("clippy::unreadable_literal", Group::Pedantic);
static LARGE: Lint = lint("clippy::large_digit_groups", Group::Pedantic);
static HEX: Lint = lint("clippy::decimal_literal_representation", Group::Restriction);

pub static RULES: &[Rule] = &[
    Rule { lints: &[&SEPARATED, &UNSEPARATED, &UNREADABLE, &LARGE, &HEX], pass: Pass::Item(literals) },
    Rule { lints: &[], pass: Pass::Body(in_arguments) },
];

struct Number<'a> {
    radix: u32,
    integer: &'a str,
    fraction: Option<&'a str>,
    suffix: &'a str,
    float: bool,
}

fn parse(text: &str) -> Option<Number<'_>> {
    let radix = match text.get(..2) {
        Some("0x") => 16,
        Some("0o") => 8,
        Some("0b") => 2,
        _ => 10,
    };
    let digits = &text[if radix == 10 { 0 } else { 2 }..];
    let end = digits.find(|c: char| !(c.is_digit(radix) || c == '_' || radix == 10 && matches!(c, '.' | 'e' | 'E' | '+' | '-'))).unwrap_or(digits.len());
    let (body, suffix) = digits.split_at(end);
    let float = radix == 10 && (body.contains(['.', 'e', 'E']) || suffix.starts_with('f'));
    let (body, exponent) = body.split_at(if radix == 10 { body.find(['e', 'E']).unwrap_or(body.len()) } else { body.len() });
    let (integer, fraction) = match body.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (body, None),
    };
    let _ = exponent;
    (!integer.is_empty()).then_some(Number { radix, integer, fraction, suffix, float })
}

/// The size of the groups of one side of the point, or what is wrong with them.
/// An `Err` without a lint is one that another rule says.
fn grouping<'a>(groups: impl Iterator<Item = &'a str>, radix: u32, long: bool) -> Result<Option<usize>, Option<(&'static Lint, &'static str)>> {
    let mut groups = groups.map(str::len);
    let first = groups.next().unwrap_or(0);
    if matches!(radix, 8 | 16)
        && let Some(second) = groups.next()
        && (!groups.all(|i| i == second) || first > second)
    {
        // `unusual_byte_groupings`.
        return Err(None);
    }
    if radix == 10
        && let Some(second) = groups.next()
    {
        if !groups.all(|x| x == second) || first > second {
            Err(None)
        } else if second > 4 {
            Err(Some((&LARGE, "digit groups should be smaller")))
        } else {
            Ok(Some(second))
        }
    } else if first > 5 && long && (radix != 2 || groups.next().is_none()) {
        Err(Some((&UNREADABLE, "long literal lacking separators")))
    } else {
        Ok(None)
    }
}

fn digits(n: &Number, fractions: bool) -> Result<(), Option<(&'static Lint, &'static str)>> {
    // A UUID is grouped as UUIDs are.
    if n.radix == 16 && n.fraction.is_none() && n.integer.split('_').map(str::len).eq([8, 4, 4, 4, 12]) {
        return Ok(());
    }
    let whole = grouping(n.integer.split('_'), n.radix, true)?;
    let Some(fraction) = n.fraction else { return Ok(()) };
    let part = grouping(fraction.rsplit('_'), n.radix, fractions)?;
    let consistent = match (whole, part) {
        (None, None) => true,
        (Some(size), None) => fraction.len() <= size,
        (None, Some(size)) => n.integer.len() <= size,
        (Some(a), Some(b)) => a == b,
    };
    if consistent { Ok(()) } else { Err(None) }
}

/// Whether the digits in hexadecimal are a round number, or one below.
fn round(hex: &str) -> bool {
    let (first, rest) = hex.split_at(1);
    let power = matches!(first, "1" | "2" | "4" | "8");
    let ones = matches!(first, "1" | "3" | "7" | "F");
    match hex.len() {
        1 => matches!(hex, "1" | "2" | "3" | "4" | "7" | "8" | "F"),
        2 | 3 => power && rest.bytes().all(|c| c == b'0') || ones && rest.bytes().all(|c| c == b'F'),
        n => {
            let middle = &hex[1..n - 1];
            power && middle.bytes().all(|c| c == b'0')
                || ones && middle.bytes().all(|c| c == b'F')
                || matches!(first, "7" | "F") && rest.bytes().all(|c| c == b'0' || c == b'F')
        }
    }
}

/// The literals in the arguments of macros, which the definition as written does not have as expressions.
fn in_arguments(cx: &mut Cx, tree: &Tree) {
    let mut seen = std::collections::HashSet::new();
    for &(a, x) in &tree.spans {
        if cx.from_macro(a) && cx.by_user((a, x)) {
            let tok = cx.ast(a).nodes[x as usize].tok;
            if seen.insert(cx.low.c.r.s.token_at(a, tok)) {
                literal(cx, a, x);
            }
        }
    }
}

fn literals(cx: &mut Cx) {
    for (a, x) in exprs::own_nodes(cx) {
        literal(cx, a, x);
    }
}

fn literal(cx: &mut Cx, a: u32, x: u32) {
    let ast = cx.ast(a);
    let n = ast.nodes[x as usize];
    if n.kind != K::Literal || ast.tokens.kind[n.tok as usize] != NUMBER {
        return;
    }
    let text = cx.low.c.r.s.token_text(a, n.tok);
    let Some(num) = parse(text) else { return };
    let at = (a, x);
    if !num.suffix.is_empty() {
        let what = if num.float { "float" } else { "integer" };
        if text[..text.len() - num.suffix.len()].ends_with('_') {
            cx.emit(
                &SEPARATED,
                at,
                format!("{what} type suffix should not be separated by an underscore"),
                vec![(NOWHERE, "help: remove the underscore".into())],
            );
        } else {
            cx.emit(&UNSEPARATED, at, format!("{what} type suffix should be separated by an underscore"), vec![(NOWHERE, "help: add an underscore".into())]);
        }
    }
    // The suffix is not a group of its own.
    let bare = Number { integer: num.integer.trim_end_matches('_'), fraction: num.fraction.map(|f| f.trim_end_matches('_')), ..num };
    if let Err(Some((l, what))) = digits(&bare, cx.settings.unreadable_fractions) {
        cx.emit(l, at, what, vec![(NOWHERE, "help: consider".into())]);
    }
    if bare.radix == 10
        && !bare.float
        && let Ok(value) = bare.integer.replace('_', "").parse::<u128>()
        && value >= cx.settings.hex_threshold
        && round(&format!("{value:X}"))
    {
        cx.emit(&HEX, at, "integer literal has a better hexadecimal representation", vec![(NOWHERE, "help: consider".into())]);
    }
}
