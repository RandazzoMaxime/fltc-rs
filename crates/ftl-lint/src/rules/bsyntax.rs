//! What is written more than it has to be, or easy to misread.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Tree};
use ftl_types::ty::Kind;

use super::bcommon::{body_nodes, node, tokens};
use crate::{Cx, Group, Lint, Pass, Rule, lint};

static PRECEDENCE: Lint = lint("clippy::precedence", Group::Complexity);
static NEG_MULTIPLY: Lint = lint("clippy::neg_multiply", Group::Style);
static FIELD_NAMES: Lint = lint("clippy::redundant_field_names", Group::Style);
static STATIC_LIFETIMES: Lint = lint("clippy::redundant_static_lifetimes", Group::Style);
static REF_ARG: Lint = lint("clippy::toplevel_ref_arg", Group::Style);

pub static RULES: &[Rule] = &[
    Rule { lints: &[&PRECEDENCE], pass: Pass::Item(precedence) },
    Rule { lints: &[&NEG_MULTIPLY], pass: Pass::Body(neg_multiply) },
    Rule { lints: &[&FIELD_NAMES], pass: Pass::Item(field_names) },
    Rule { lints: &[&STATIC_LIFETIMES], pass: Pass::Item(static_lifetimes) },
    Rule { lints: &[&REF_ARG], pass: Pass::Item(ref_arg) },
];

fn arithmetic(k: K) -> bool {
    matches!(k, K::Add | K::Sub | K::Mul | K::Div | K::Rem)
}

/// Mixes of bit operations with others, without parentheses.
fn precedence(cx: &mut Cx) {
    let Some((a, nodes)) = body_nodes(cx) else { return };
    let ast = cx.ast(a);
    for x in nodes {
        let n = ast.nodes[x as usize];
        // Mixes of bit operations only are another lint.
        if !matches!(n.kind, K::Shl | K::Shr | K::BitAnd | K::BitOr | K::BitXor) {
            continue;
        }
        let hides = |y: u32| arithmetic(ast.nodes[y as usize].kind);
        if (hides(n.a) || hides(n.b)) && !cx.from_macro(a) && ast.tokens.from(n.tok) == 0 {
            cx.emit(&PRECEDENCE, (a, x), "operator precedence might not be obvious", vec![]);
        }
    }
}

/// `x * -1`
fn neg_multiply(cx: &mut Cx, tree: &Tree) {
    for (k, x) in tree.exprs.iter().enumerate() {
        let E::Bin(K::Mul, left, right) = x.e else { continue };
        let (a, n) = node(cx, tree, k as u32);
        if n.kind != K::Mul || cx.from_macro(a) {
            continue;
        }
        let ast = cx.ast(a);
        let unary = |y: u32| matches!(ast.nodes[y as usize].kind, K::Neg | K::Not | K::Deref);
        let minus_one = |y: u32| {
            let y = ast.nodes[y as usize];
            y.kind == K::Neg && ast.nodes[y.a as usize].kind == K::Literal && {
                let text = tokens(cx, a, y.a);
                let digits = text.first().map_or("", |t| t.1);
                let value = digits.split(['i', 'u', 'f']).next().unwrap_or("").trim_end_matches('_');
                matches!(value, "1" | "1.0" | "1.")
            }
        };
        let other = match (unary(n.a), unary(n.b)) {
            (true, false) if minus_one(n.a) => right,
            (false, true) if minus_one(n.b) => left,
            _ => continue,
        };
        if matches!(cx.kind(tree.exprs[other as usize].ty), Kind::Prim(_)) {
            cx.emit(&NEG_MULTIPLY, tree.spans[k], "this multiplication by -1 can be written more succinctly", vec![]);
        }
    }
}

/// `S { a: a }`
fn field_names(cx: &mut Cx) {
    if !cx.msrv_is(1, 17) {
        return;
    }
    let Some((a, nodes)) = body_nodes(cx) else { return };
    let ast = cx.ast(a);
    for x in nodes {
        let n = ast.nodes[x as usize];
        if n.kind != K::FieldInit || n.a == 0 || ast.tokens.from(n.tok) != 0 {
            continue;
        }
        let value = tokens(cx, a, n.a);
        if ast.nodes[n.a as usize].kind == K::Path && value.len() == 1 && value[0].1 == cx.text_or(a, n.tok) {
            cx.emit(&FIELD_NAMES, (a, x), "redundant field names in struct initialization", vec![]);
        }
    }
}

/// `const X: &'static str`
fn static_lifetimes(cx: &mut Cx) {
    let def = cx.def(cx.d);
    if !matches!(def.kind, K::Const | K::Static) || def.node == 0 || cx.from_macro(def.ast) || !cx.msrv_is(1, 17) {
        return;
    }
    // Those of impls and traits need the lifetime.
    if matches!(cx.def(def.parent).kind, K::Impl | K::Trait) {
        return;
    }
    let what = if def.kind == K::Const { "constants" } else { "statics" };
    let ty = cx.parts(cx.d)[if def.kind == K::Const { 2 } else { 1 }];
    let ast = cx.ast(def.ast);
    let mut left = vec![ty];
    let mut found = vec![];
    while let Some(t) = left.pop() {
        if t == 0 {
            continue;
        }
        let n = ast.nodes[t as usize];
        match n.kind {
            K::Array | K::Slice => left.push(n.a),
            K::TupleType => left.extend(ast.list(n.a)),
            K::Ref | K::RefMut => {
                let inner = ast.nodes[n.a as usize].kind;
                if n.b != 0 && cx.text(def.ast, n.b) == "'static" && matches!(inner, K::Path | K::Slice | K::Array | K::TupleType) {
                    found.push(n.b);
                }
                left.push(n.a);
            }
            _ => {}
        }
    }
    found.sort_unstable();
    for tok in found {
        let at = (u32::MAX, cx.low.c.r.s.token_at(def.ast, tok));
        cx.emit(&STATIC_LIFETIMES, at, format!("{what} have by default a `'static` lifetime"), vec![]);
    }
}

/// `let ref x = y;` and `fn f(ref x: T)`
fn ref_arg(cx: &mut Cx) {
    let def = cx.def(cx.d);
    if def.kind != K::Fn || def.node == 0 || cx.from_macro(def.ast) {
        return;
    }
    let ast = cx.ast(def.ast);
    // `ref`, but not `ref x @ ..`.
    let by_ref = |p: u32| p != 0 && ast.nodes[p as usize].kind == K::Bind && ast.nodes[p as usize].b & 1 != 0 && ast.nodes[p as usize].a == 0;
    let params = cx.parts(cx.d)[2];
    for &p in if params == 0 { &[][..] } else { ast.list(params) } {
        let n = ast.nodes[p as usize];
        if n.kind == K::Param && by_ref(n.a) {
            let text = "`ref` directly on a function parameter does not prevent taking ownership of the passed argument. Consider using a reference type instead";
            cx.emit(&REF_ARG, (def.ast, n.a), text, vec![]);
        }
    }
    let Some((a, nodes)) = body_nodes(cx) else { return };
    for x in nodes {
        let n = ast.nodes[x as usize];
        if n.kind == K::Let
            && let &[pat, _, value, _] = ast.list(n.a)
            && by_ref(pat)
            && value != 0
        {
            cx.emit(&REF_ARG, (a, pat), "`ref` on an entire `let` pattern is discouraged, take a reference with `&` instead", vec![]);
        }
    }
}
