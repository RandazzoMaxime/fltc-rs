//! `implicit_saturating_add`, `manual_rotate`, `manual_range_patterns` and `manual_async_fn`: written out
//! where the language or the library has a form of its own.

use ftl_syntax::Kind as K;
use ftl_syntax::ast::Id as Node;
use ftl_types::tree::{E, Id, Stmt, Tree};
use ftl_types::ty::Kind;

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, help, lint};

static SATURATING_ADD: Lint = lint("clippy::implicit_saturating_add", Group::Style);
static ROTATE: Lint = lint("clippy::manual_rotate", Group::Style);
static RANGE_PATTERNS: Lint = lint("clippy::manual_range_patterns", Group::Complexity);
static ASYNC_FN: Lint = lint("clippy::manual_async_fn", Group::Style);

pub static RULES: &[Rule] = &[
    Rule { lints: &[&SATURATING_ADD, &ROTATE, &RANGE_PATTERNS], pass: Pass::Body(by_hand) },
    Rule { lints: &[&ASYNC_FN], pass: Pass::Item(async_fn) },
];

/// The greatest value of an integer type, and how many bits it has.
fn integer(cx: &Cx, t: ftl_types::ty::Ty) -> Option<(u128, u32)> {
    let Kind::Prim(n @ 3..=14) = cx.kind(t) else { return None };
    let bits = match help::prim_name(n) {
        "i8" | "u8" => 8,
        "i16" | "u16" => 16,
        "i32" | "u32" => 32,
        "i128" | "u128" => 128,
        _ => 64,
    };
    let unsigned = n >= 9;
    Some((u128::MAX >> (128 - bits + u32::from(!unsigned)), bits))
}

/// The value of a number that was written or of a `MAX` of the library.
fn value(cx: &Cx, tree: &Tree, x: Id) -> Option<u128> {
    match tree.exprs[x as usize].e {
        E::Int(n) => Some(n.get()),
        E::Const(d, _) if cx.name(d) == "MAX" && cx.crate_of(d) == "core" => integer(cx, tree.exprs[x as usize].ty).map(|i| i.0),
        _ => None,
    }
}

fn by_hand(cx: &mut Cx, tree: &Tree) {
    or_patterns(cx, tree);
    for k in 0..tree.exprs.len() as Id {
        match tree.exprs[k as usize].e {
            E::If(cond, then, None) => saturating_add(cx, tree, k, cond, then),
            E::Bin(K::Add | K::BitOr, l, r) => rotate(cx, tree, k, l, r),
            _ => {}
        }
    }
}

fn saturating_add(cx: &mut Cx, tree: &Tree, k: Id, cond: Id, then: Id) {
    let E::Bin(op, l, r) = tree.exprs[cond as usize].e else { return };
    let (limit, target) = match (value(cx, tree, r), value(cx, tree, l)) {
        (Some(c), _) if matches!(op, K::Ne | K::Lt) => (c, l),
        (_, Some(c)) if matches!(op, K::Ne | K::Gt) => (c, r),
        _ => return,
    };
    let E::Block(stmts, end) = &tree.exprs[then as usize].e else { return };
    let only = match (&stmts[..], end) {
        ([Stmt::Expr(y)], None) => *y,
        ([], Some(y)) => *y,
        _ => return,
    };
    let E::AssignOp(_, to, one) = tree.exprs[only as usize].e else { return };
    let Some(at) = help::at(cx, tree, k) else { return };
    let Some(written) = help::at(cx, tree, only) else { return };
    let adds = help::snippet(cx, written).contains("+=") && help::int(tree, one) == Some(1) && help::node_kind(cx, tree, one) == K::Literal;
    if adds && help::same(tree, target, to) && integer(cx, tree.exprs[to as usize].ty).is_some_and(|i| i.0 == limit) {
        cx.emit(&SATURATING_ADD, at, "manual saturating add detected", vec![(NOWHERE, "help: use instead `saturating_add`".into())]);
    }
}

fn rotate(cx: &mut Cx, tree: &Tree, k: Id, l: Id, r: Id) {
    let shift = |x: Id| match tree.exprs[x as usize].e {
        E::Bin(op @ (K::Shl | K::Shr), a, n) => Some((op, a, n)),
        _ => None,
    };
    let (Some((d1, a, n)), Some((d2, b, m))) = (shift(l), shift(r)) else { return };
    let Some((_, bits)) = integer(cx, tree.exprs[k as usize].ty) else { return };
    if d1 == d2 || !help::same(tree, a, b) || help::at(cx, tree, a).is_none() || help::at(cx, tree, b).is_none() {
        return;
    }
    let bits = u128::from(bits);
    let sum = |x: Id, y: Id| value(cx, tree, x).zip(value(cx, tree, y)).is_some_and(|(x, y)| x.checked_add(y) == Some(bits));
    // `n` and `W - n`, or `n` and `(W - 1) ^ n`.
    let rest = |amount: Id, other: Id| match tree.exprs[other as usize].e {
        E::Bin(op @ (K::Sub | K::BitXor), w, y) => {
            help::same(tree, amount, y) && value(cx, tree, w) == Some(if op == K::Sub { bits } else { bits - 1 })
        }
        _ => false,
    };
    if (sum(n, m) || rest(n, m) || rest(m, n)) && let Some(at) = help::at(cx, tree, k) {
        let notes = vec![(NOWHERE, "help: this expression can be rewritten with `rotate_left` or `rotate_right`".into())];
        // Parentheses around the whole are part of where clippy shows it.
        let ast = cx.ast(at.0);
        let around = (0..ast.nodes.len() as u32).find(|&p| ast.nodes[p as usize].kind == K::Paren && ast.nodes[p as usize].a == at.1);
        cx.emit(&ROTATE, (at.0, around.unwrap_or(at.1)), "there is no need to manually implement bit rotation", notes);
    }
}

/// Of the typed patterns, as those in the arguments of a macro such as `matches!` are among them.
fn or_patterns(cx: &mut Cx, tree: &Tree) {
    let mut told = std::collections::HashSet::new();
    for &(a, x) in &tree.pat_spans {
        let ast = cx.ast(a);
        let n = ast.nodes[x as usize];
        if n.kind == K::Or && n.a != 0 && told.insert((a, x)) && range_pattern(cx, a, ast.list(n.a)) {
            cx.emit(&RANGE_PATTERNS, (a, x), "this OR pattern can be rewritten using a range", vec![(NOWHERE, "help: try".into())]);
        }
    }
}

/// An integer, character or byte that is written.
fn number(text: &str) -> Option<i128> {
    let text = text.trim();
    if let Some(rest) = text.strip_prefix('-') {
        return number(rest).map(|n| -n);
    }
    let quoted = text.strip_prefix('b').unwrap_or(text);
    if let Some(c) = quoted.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')) {
        return c.chars().next().filter(|x| c.len() == 1 && x.is_ascii_alphanumeric()).map(|x| x as i128);
    }
    let mut text = text.replace('_', "");
    for suffix in ["i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize"] {
        if let Some(t) = text.strip_suffix(suffix) {
            text = t.into();
            break;
        }
    }
    let (digits, radix) = match text.get(..2) {
        Some("0x") => (&text[2..], 16),
        Some("0o") => (&text[2..], 8),
        Some("0b") => (&text[2..], 2),
        _ => (&text[..], 10),
    };
    i128::from_str_radix(digits, radix).ok()
}

/// A literal as written, by where it starts: in the arguments of a macro, what follows it may be elsewhere.
fn literal<'a>(cx: &Cx<'_, 'a>, a: u32, x: Node) -> &'a str {
    let s = cx.low.c.r.s;
    let from = cx.ast(a).tokens.start[crate::syntax::first_token(cx.ast(a), x) as usize] as usize;
    let Some(text) = s.text.get(from..) else { return "" };
    let sign = usize::from(text.starts_with('-'));
    let rest = &text[sign..];
    let quoted = rest.strip_prefix('b').unwrap_or(rest);
    let end = if let Some(inside) = quoted.strip_prefix('\'') {
        inside.find('\'').map_or(0, |i| rest.len() - inside.len() + i + 1)
    } else {
        rest.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(rest.len())
    };
    &text[..sign + end]
}

fn range_pattern(cx: &Cx, a: u32, alternatives: &[Node]) -> bool {
    let ast = cx.ast(a);
    let mut numbers = std::collections::HashSet::new();
    let mut ranges = vec![];
    for &x in alternatives {
        let n = ast.nodes[x as usize];
        match n.kind {
            K::Range | K::RangeInclusive if n.a != 0 && n.b != 0 => {
                let (Some(low), Some(high)) = (number(literal(cx, a, n.a)), number(literal(cx, a, n.b))) else { return false };
                ranges.push((low, if n.kind == K::Range { high - 1 } else { high }));
            }
            _ => {
                let lit = matches!(n.kind, K::Literal | K::Neg);
                let Some(v) = number(literal(cx, a, x)).filter(|_| lit) else { return false };
                numbers.insert(v);
            }
        }
    }
    if !(alternatives.len() >= 3 || alternatives.len() > 1 && !ranges.is_empty()) {
        return false;
    }
    let least = numbers.iter().copied().chain(ranges.iter().map(|r| r.0)).min();
    let most = numbers.iter().copied().chain(ranges.iter().map(|r| r.1)).max();
    let (Some(mut at), Some(most)) = (least, most) else { return false };
    while at <= most {
        if numbers.contains(&at) {
            at += 1;
        } else if let Some(end) = ranges.iter().filter(|r| r.0 <= at && at <= r.1).map(|r| r.1).max() {
            at = end + 1;
        } else {
            return false;
        }
    }
    true
}

/// `fn f() -> impl Future<Output = T> { async move { .. } }`.
fn async_fn(cx: &mut Cx) {
    let def = cx.def(cx.d);
    if def.kind != K::Fn || def.node == 0 || cx.from_macro(def.ast) || help::qualifier(cx, cx.d, "async") {
        return;
    }
    if cx.def(cx.parent(cx.d)).kind == K::Trait {
        return;
    }
    let parts = cx.parts(cx.d);
    let (ret, body) = (parts[3], parts[4]);
    if ret == 0 || body == 0 {
        return;
    }
    let head = help::signature(cx, cx.d);
    let Some((params, ret)) = head.rsplit_once("->") else { return };
    if !ret.trim_start().starts_with("impl ") || !ret.contains("Future<") || !ret.contains("Output") || ret.contains("use<") || ret.contains(" where ") {
        return;
    }
    // The result has to hold all that `async fn` would.
    let edition = cx.low.c.r.s.crates[cx.krate() as usize].unit.edition;
    if edition < 2024 && (params.contains('&') || params.contains('\'')) && !ret.contains("'_") && !ret.contains("'static") {
        return;
    }
    let text = help::snippet(cx, (def.ast, body));
    let Some(inside) = text.strip_prefix('{').and_then(|t| t.strip_suffix('}')).map(str::trim) else { return };
    let mut inside = inside;
    while inside.starts_with("//") {
        inside = inside.split_once('\n').map_or("", |l| l.1).trim_start();
    }
    let Some(block) = inside.strip_prefix("async") else { return };
    let block = block.trim_start().strip_prefix("move").unwrap_or(block).trim_start();
    if !block.starts_with('{') {
        return;
    }
    // Nothing may come after the block.
    let mut open = 0;
    let end = block.char_indices().find(|&(_, c)| {
        open += i32::from(c == '{') - i32::from(c == '}');
        open == 0
    });
    if end.is_some_and(|(i, _)| i + 1 == block.len()) {
        let notes = vec![(NOWHERE, "help: make the function `async` and return the output of the future directly".into())];
        cx.emit(&ASYNC_FN, (def.ast, def.node), "this function can be simplified using the `async fn` syntax", notes);
    }
}
