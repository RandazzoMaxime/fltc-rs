//! Small lints: whole slices, temporaries that are assigned to, constructors and operators with odd names.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, Tree};
use ftl_types::ty::{Kind, Ty};

use super::bcommon::{body_nodes, literal_bool, node, tokens};
use crate::{Cx, Group, Lint, Pass, Rule, lint};

static SLICING: Lint = lint("clippy::redundant_slicing", Group::Complexity);
static TEMPORARY: Lint = lint("clippy::temporary_assignment", Group::Complexity);
static READONLY: Lint = lint("clippy::permissions_set_readonly_false", Group::Suspicious);
static OPTION_ENV: Lint = lint("clippy::option_env_unwrap", Group::Correctness);
static SELF_NAMED: Lint = lint("clippy::self_named_constructors", Group::Style);
static ARITHMETIC: Lint = lint("clippy::suspicious_arithmetic_impl", Group::Suspicious);
static OP_ASSIGN: Lint = lint("clippy::suspicious_op_assign_impl", Group::Suspicious);

pub static RULES: &[Rule] = &[
    Rule { lints: &[&SLICING, &READONLY, &TEMPORARY], pass: Pass::Body(typed) },
    Rule { lints: &[&OPTION_ENV], pass: Pass::Item(written) },
    Rule { lints: &[&SELF_NAMED], pass: Pass::Item(self_named) },
    Rule { lints: &[&ARITHMETIC, &OP_ASSIGN], pass: Pass::Body(suspicious_operator) },
];

fn typed(cx: &mut Cx, tree: &Tree) {
    for (k, x) in tree.exprs.iter().enumerate() {
        let (a, w) = tree.spans[k];
        match x.e {
            // `&x[..]` where `x` is a slice or `str` already.
            E::Ref(false, _) if !cx.from_macro(a) => {
                let ast = cx.ast(a);
                let n = ast.nodes[w as usize];
                if n.kind != K::Ref || ast.tokens.from(n.tok) != 0 {
                    continue;
                }
                let index = ast.nodes[n.a as usize];
                if index.kind != K::Index || index.b == 0 {
                    continue;
                }
                let range = ast.nodes[index.b as usize];
                if range.kind != K::Range || range.a != 0 || range.b != 0 {
                    continue;
                }
                // As written, before what the compiler puts around it.
                let written = (0..tree.exprs.len())
                    .find(|&e| tree.spans[e] == (a, index.a) && !matches!(tree.exprs[e].e, E::Deref(_) | E::OverDeref(_) | E::Ref(..) | E::Coerce(_)));
                let Some(indexed) = written else { continue };
                let ty = tree.exprs[indexed].ty;
                // Under `&mut`, the slice is what makes a value that may change.
                let changed = tree.exprs.iter().any(|e| matches!(e.e, E::Ref(true, y) if y == k as Id));
                if ty == x.ty && !changed && matches!(cx.kind(ty), Kind::Ref(false, _)) {
                    cx.emit(&SLICING, (a, w), "redundant slicing of the whole range", vec![]);
                }
            }
            E::Call(f, ref args) if args.len() == 2 && !cx.from_macro(a) => {
                let Some(d) = cx.called(tree, f) else { continue };
                if cx.name(d) == "set_readonly"
                    && cx.crate_of(d) == "std"
                    && cx.adt(cx.peel(tree.exprs[args[0] as usize].ty)).is_some_and(|t| t.0 == "Permissions")
                    && literal_bool(cx, tree, args[1]) == Some(false)
                    && node(cx, tree, k as Id).1.kind == K::Method
                {
                    let notes = vec![
                        (crate::NOWHERE, "note: on Unix platforms this results in the file being world writable".into()),
                        (crate::NOWHERE, "help: you can set the desired permissions using `PermissionsExt`".into()),
                    ];
                    cx.emit(&READONLY, (a, w), "call to `set_readonly` with argument `false`", notes);
                }
            }
            E::Assign(to, _) if !cx.from_macro(a) => {
                let mut base = to;
                let mut parts = 0;
                while let E::Field(y, _) | E::Index(y, _) = tree.exprs[base as usize].e {
                    (base, parts) = (y, parts + 1);
                }
                let (b, n) = tree.spans[base as usize];
                if parts > 0 && matches!(cx.ast(b).nodes[n as usize].kind, K::StructExpr | K::TupleExpr) && matches!(tree.exprs[base as usize].e, E::Adt(..) | E::Tuple(_)) {
                    cx.emit(&TEMPORARY, (a, w), "assignment to temporary", vec![]);
                }
            }
            _ => {}
        }
    }
}

fn written(cx: &mut Cx) {
    let Some((a, nodes)) = body_nodes(cx) else { return };
    let ast = cx.ast(a);
    for x in nodes {
        let n = ast.nodes[x as usize];
        if ast.tokens.from(n.tok) != 0 {
            continue;
        }
        if n.kind == K::Method {
            let parts = ast.list(n.b);
            let name = cx.text_or(a, ast.nodes[parts[0] as usize].tok);
            let on = ast.nodes[n.a as usize];
            if matches!(name, "unwrap" | "expect") && on.kind == K::MacroCall {
                let path = tokens(cx, a, on.a);
                if path.last().is_some_and(|t| t.1 == "option_env") {
                    let text = "this will panic at run-time if the environment variable doesn't exist at compile-time";
                    let notes = vec![(crate::NOWHERE, "help: consider using the `env!` macro instead".into())];
                    cx.emit(&OPTION_ENV, (a, x), text, notes);
                }
            }
        }
    }
}

/// Whether the type is or holds the struct or enum.
fn holds(cx: &Cx, t: Ty, adt: u32, depth: u32) -> bool {
    if depth > 6 {
        return false;
    }
    match cx.kind(t) {
        Kind::Adt(d, args) => d == adt || cx.low.c.t.get(args).iter().any(|&u| holds(cx, u, adt, depth + 1)),
        Kind::Ref(_, u) => holds(cx, u, adt, depth + 1),
        Kind::Tuple(l) => cx.low.c.t.get(l).iter().any(|&u| holds(cx, u, adt, depth + 1)),
        _ => false,
    }
}

/// `impl Foo { fn foo() -> Foo }`
fn self_named(cx: &mut Cx) {
    let def = cx.def(cx.d);
    if def.kind != K::Fn || def.node == 0 || cx.from_macro(def.ast) || cx.def(def.parent).kind != K::Impl {
        return;
    }
    let i = cx.low.c.implementation(def.parent);
    let Kind::Adt(adt, _) = cx.kind(i.this) else { return };
    if i.of.is_some() || cx.def(adt).krate != cx.krate() {
        return;
    }
    let name = cx.name(cx.d);
    let of = cx.name(adt).to_lowercase();
    if name != of && name.replace('_', "") != of {
        return;
    }
    let ast = cx.ast(def.ast);
    let params = cx.parts(cx.d)[2];
    if params != 0 && ast.list(params).first().is_some_and(|&p| ast.nodes[p as usize].kind == K::SelfParam) {
        return;
    }
    let sig = cx.low.c.sig(cx.d);
    if holds(cx, sig.ret, adt, 0) {
        cx.emit(&SELF_NAMED, (def.ast, def.node), format!("constructor `{name}` has the same name as the type"), vec![]);
    }
}

const OPERATORS: [(K, &str, &str); 10] = [
    (K::Add, "Add", "+"),
    (K::Sub, "Sub", "-"),
    (K::Mul, "Mul", "*"),
    (K::Div, "Div", "/"),
    (K::Rem, "Rem", "%"),
    (K::BitAnd, "BitAnd", "&"),
    (K::BitOr, "BitOr", "|"),
    (K::BitXor, "BitXor", "^"),
    (K::Shl, "Shl", "<<"),
    (K::Shr, "Shr", ">>"),
];

/// The only operator in `impl Add` is `-`.
fn suspicious_operator(cx: &mut Cx, tree: &Tree) {
    let def = cx.def(cx.d);
    if def.kind != K::Fn || cx.def(def.parent).kind != K::Impl {
        return;
    }
    let i = cx.low.c.implementation(def.parent);
    let Some((tr, _)) = i.of else { return };
    if cx.crate_of(tr) != "core" {
        return;
    }
    let of = cx.name(tr);
    let assign = of.strip_suffix("Assign").filter(|o| OPERATORS.iter().any(|x| x.1 == *o));
    if assign.is_none() && !OPERATORS.iter().any(|x| x.1 == of) {
        return;
    }
    let Some((a, nodes)) = body_nodes(cx) else { return };
    let ast = cx.ast(a);
    let mut found = vec![];
    let mut count = 0;
    for x in nodes {
        let n = ast.nodes[x as usize];
        let operator = OPERATORS.iter().any(|o| o.0 == n.kind) || n.kind == K::AssignOp;
        if operator || matches!(n.kind, K::Eq | K::Ne | K::Lt | K::Gt | K::Le | K::Ge | K::And | K::LogicOr | K::Neg | K::Not) {
            count += 1;
        }
        if operator {
            found.push(x);
        }
    }
    let (1, Some(&x)) = (count, found.first()) else { return };
    let n = ast.nodes[x as usize];
    // The operator of `a += b` is the first character of its token.
    let written = if n.kind == K::AssignOp {
        let from = ast.tokens.start[n.tok as usize] as usize;
        let text = cx.low.c.r.s.text.get(from..).unwrap_or("");
        OPERATORS.iter().rfind(|o| text.starts_with(o.2))
    } else {
        OPERATORS.iter().find(|o| o.0 == n.kind)
    };
    let Some(&(_, trait_name, sign)) = written else { return };
    if assign.unwrap_or(of) == trait_name || ast.tokens.from(n.tok) != 0 || !tree.spans.contains(&(a, x)) {
        return;
    }
    let lint = if assign.is_some() { &OP_ASSIGN } else { &ARITHMETIC };
    let at = (u32::MAX, cx.low.c.r.s.token_at(a, n.tok));
    cx.emit(lint, at, format!("suspicious use of `{sign}` in `{of}` impl"), vec![]);
}
