//! Casts into the type that the value has already.

use ftl_syntax::Kind as K;
use ftl_types::tree::{E, Id, P, Stmt, Tree};
use ftl_types::ty::Kind;

use crate::expr::{self, ty, written};
use crate::{Cx, Group, Lint, Pass, Rule, lint, syntax};

static UNNECESSARY_CAST: Lint = lint("clippy::unnecessary_cast", Group::Complexity);

pub static RULES: &[Rule] = &[Rule { lints: &[&UNNECESSARY_CAST], pass: Pass::Body(casts) }];

/// A literal as it is written: whether it is a float, its suffix, and whether it is written in base 10.
struct Number<'a> {
    float: bool,
    suffix: &'a str,
    decimal: bool,
    text: &'a str,
}

fn number(text: &str) -> Option<Number<'_>> {
    if !text.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let based = text.len() > 1 && matches!(&text[..2], "0x" | "0o" | "0b");
    let suffixes = ["i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize", "f16", "f32", "f64", "f128"];
    let suffix = suffixes.iter().rev().filter(|s| text.ends_with(*s) && !(based && s.starts_with('f'))).max_by_key(|s| s.len()).copied().unwrap_or("");
    let digits = text[..text.len() - suffix.len()].trim_end_matches('_');
    let float = suffix.starts_with('f') || !based && digits.contains(['.', 'e', 'E']);
    Some(Number { float, suffix, decimal: !based, text: digits })
}

/// The literal that the cast is of, with a sign or `!` around it.
fn literal<'a>(cx: &Cx<'_, 'a>, a: u32, mut x: u32) -> Option<Number<'a>> {
    let ast = cx.ast(a);
    while ast.nodes[x as usize].kind == K::Paren {
        x = ast.nodes[x as usize].a;
    }
    if matches!(ast.nodes[x as usize].kind, K::Neg | K::Not) {
        x = ast.nodes[x as usize].a;
    }
    if ast.nodes[x as usize].kind != K::Literal {
        return None;
    }
    number(syntax::snippet(cx.low.c.r.s, a, x))
}

/// The names of the type aliases of the program, which types do not tell apart from what they stand for.
fn names_alias(cx: &Cx, a: u32, ty_node: u32) -> bool {
    let ast = cx.ast(a);
    let mut found = false;
    syntax::walk(ast, ty_node, &mut |x| {
        let n = ast.nodes[x as usize];
        if n.kind == K::Segment {
            let name = cx.text(a, n.tok);
            found |= name.starts_with("c_") || cx.defs().any(|d| cx.def(d).kind == K::TypeAlias && !matches!(cx.def(cx.def(d).parent).kind, K::Trait | K::Impl) && cx.name(d) == name);
        }
        true
    });
    found
}

/// Whether the value may come from something that is said to have the type of an alias.
fn of_alias(cx: &mut Cx, tree: &Tree, x: Id, depth: u32) -> bool {
    if depth > 4 {
        return true;
    }
    if let E::Local(local) = tree.exprs[x as usize].e
        && let Some((pattern, value)) = binding(tree, local)
    {
        let (a, p) = tree.pat_spans[pattern as usize];
        let ast = cx.ast(a);
        let declared = (0..ast.nodes.len()).find(|&k| ast.nodes[k].kind == K::Let && ast.list(ast.nodes[k].a)[0] == p);
        if let Some(k) = declared {
            let t = ast.list(ast.nodes[k].a)[1];
            if t != 0 && names_alias(cx, a, t) {
                return true;
            }
        }
        if let Some(v) = value {
            if let E::Cast(_) = tree.exprs[v as usize].e {
                let (a, n) = expr::at(tree, v);
                if names_alias(cx, a, cx.ast(a).nodes[n as usize].b) {
                    return true;
                }
            }
            return of_alias(cx, tree, v, depth + 1);
        }
    }
    if let Kind::FnDef(d, _) = cx.kind(ty(tree, x)) {
        let def = cx.def(d);
        if def.kind == K::Fn && !matches!(cx.def(def.parent).kind, K::Impl | K::Trait) {
            // Nothing is known about one of another crate.
            if def.krate != cx.krate() {
                return true;
            }
            let ret = cx.parts(d)[3];
            if ret != 0 && names_alias(cx, def.ast, ret) {
                return true;
            }
        }
    }
    let mut found = false;
    let mut below = vec![];
    if !matches!(tree.exprs[x as usize].e, E::Closure(_)) {
        expr::each_child(cx, tree, x, &mut |y| below.push(y));
    }
    for y in below {
        found |= of_alias(cx, tree, y, depth);
    }
    found
}

/// The pattern of the `let` that binds a local by itself, and its value.
fn binding(tree: &Tree, local: u32) -> Option<(u32, Option<Id>)> {
    tree.exprs.iter().find_map(|x| {
        let E::Block(ref stmts, _) = x.e else { return None };
        stmts.iter().find_map(|s| match s {
            Stmt::Let(p, v, _) if matches!(tree.pats[*p as usize].p, P::Bind(l, ..) if l == local) => Some((*p, *v)),
            _ => None,
        })
    })
}

fn casts(cx: &mut Cx, tree: &Tree) {
    let walk = expr::walk(cx, tree);
    for &k in &walk.order {
        let E::Cast(inner) = tree.exprs[k as usize].e else { continue };
        if !written(cx, tree, k) || expr::node(cx, tree, k) != K::Cast {
            continue;
        }
        let (a, node) = expr::at(tree, k);
        let n = cx.ast(a).nodes[node as usize];
        let (to, from) = (ty(tree, k), ty(tree, expr::unadjusted(tree, inner)));
        let written_type = syntax::snippet(cx.low.c.r.s, a, n.b);
        if let Kind::Ptr(..) = cx.kind(from)
            && from == to
        {
            if cx.ast(a).nodes[n.b as usize].kind != K::Path && !written_type.contains('_') && !names_alias(cx, a, n.b) {
                let (f, t) = (cx.low.c.show(from), cx.low.c.show(to));
                let text = format!("casting raw pointers to the same type and constness is unnecessary (`{f}` -> `{t}`)");
                cx.emit(&UNNECESSARY_CAST, (a, node), text, vec![]);
            }
            continue;
        }
        // Only to a type that is written as the built-in one.
        if expr::prim_name(cx, to) != Some(written_type) || of_alias(cx, tree, inner, 0) {
            continue;
        }
        let to_name = written_type;
        let kind = |float: bool| if float { "float" } else { "integer" };
        if let Some(lit) = literal(cx, a, n.a) {
            let float_to = expr::is_float(cx, to);
            let fits = |text: &str| {
                let digits: String = text.chars().filter(|&c| c != '_').collect();
                let used = digits.parse::<u128>().map_or(0, |v| 128 - v.leading_zeros());
                let mantissa = match to_name {
                    "f32" => 23,
                    "f64" => 52,
                    _ => 0,
                };
                used != 0 && mantissa != 0 && used <= mantissa
            };
            let lint_literal = if !lit.float && float_to && lit.decimal && fits(lit.text) {
                true
            } else if lit.suffix.is_empty() {
                if lit.float != float_to || !(float_to || expr::is_integer(cx, to)) {
                    continue;
                }
                true
            } else {
                lit.suffix == to_name
            };
            if lint_literal {
                let text = format!("casting {} literal to `{to_name}` is unnecessary", kind(lit.float));
                cx.emit(&UNNECESSARY_CAST, (a, node), text, vec![]);
                continue;
            }
        }
        if from != to {
            continue;
        }
        // Without the cast the type of an unsuffixed literal may no longer be known for a method.
        let inferred = matches!(cx.ast(a).nodes[n.a as usize].kind, K::Method | K::Mul | K::Div | K::Add | K::Sub | K::Paren | K::Neg);
        if inferred && has_unsuffixed(cx, a, n.a) && reaches_method(cx, tree, &walk, k) {
            continue;
        }
        let text = format!("casting to the same type is unnecessary (`{to_name}` -> `{to_name}`)");
        cx.emit(&UNNECESSARY_CAST, (a, node), text, vec![]);
    }
}

fn behind_refs(tree: &Tree, mut x: Id) -> u32 {
    loop {
        match tree.exprs[x as usize].e {
            E::Ref(_, y) | E::Deref(y) | E::Coerce(y) => x = y,
            E::Local(l) => return l,
            _ => return u32::MAX,
        }
    }
}

/// Whether the value is part of what a method is called on, also through a `let`.
fn reaches_method(cx: &mut Cx, tree: &Tree, walk: &expr::Walk, mut x: Id) -> bool {
    while let Some(p) = walk.parent(x) {
        match tree.exprs[p as usize].e {
            E::Call(_, ref args) if expr::node(cx, tree, p) == K::Method && args.first() == Some(&x) => return true,
            E::Block(ref stmts, end) => {
                let local = stmts.iter().find_map(|s| match s {
                    Stmt::Let(q, Some(v), _) if *v == x => match tree.pats[*q as usize].p {
                        P::Bind(l, ..) => Some(l),
                        _ => None,
                    },
                    _ => None,
                });
                if let Some(l) = local
                    && !end.is_some_and(|e| behind_refs(tree, e) == l)
                {
                    return walk.order.iter().any(|&y| match tree.exprs[y as usize].e {
                        E::Call(_, ref args) if expr::node(cx, tree, y) == K::Method => {
                            args.first().is_some_and(|&r| behind_refs(tree, r) == l)
                        }
                        _ => false,
                    });
                }
            }
            _ => {}
        }
        x = p;
    }
    false
}

fn has_unsuffixed(cx: &Cx, a: u32, x: u32) -> bool {
    let ast = cx.ast(a);
    let mut found = false;
    syntax::walk(ast, x, &mut |y| {
        if ast.nodes[y as usize].kind == K::Literal {
            found |= number(syntax::snippet(cx.low.c.r.s, a, y)).is_some_and(|n| n.suffix.is_empty());
        }
        true
    });
    found
}
