//! Types as they are written.

use ftl_syntax::ast::Id;
use ftl_syntax::parse::qual;
use ftl_syntax::{Ast, Kind as K};

use crate::{Cx, Group, Lint, Pass, Rule, lint, syntax};

static TYPE_COMPLEXITY: Lint = lint("clippy::type_complexity", Group::Complexity);

pub static RULES: &[Rule] = &[Rule { lints: &[&TYPE_COMPLEXITY], pass: Pass::Item(type_complexity) }];

/// Those of signatures, fields, constants, aliases in impls and traits, and of `let`.
fn type_complexity(cx: &mut Cx) {
    let def = cx.def(cx.d);
    if cx.from_macro(def.ast) || def.node == 0 {
        return;
    }
    let parent = cx.def(def.parent);
    let trait_impl = parent.kind == K::Impl && cx.parts(def.parent)[1] != 0;
    let ast = cx.ast(def.ast);
    let mut types = vec![];
    match def.kind {
        K::Fn => {
            let parts = cx.parts(cx.d);
            if !trait_impl {
                for &p in if parts[2] == 0 { &[] } else { ast.list(parts[2]) } {
                    if let Some(p) = cx.low.c.r.strip(def.ast, p)
                        && ast.nodes[p as usize].kind == K::Param
                    {
                        types.push(ast.nodes[p as usize].b);
                    }
                }
                // What an `async fn` gives is an opaque type, which is not looked into.
                if parts[5] & qual::ASYNC == 0 {
                    types.push(parts[3]);
                }
            }
            lets(ast, parts[4], &mut types);
        }
        K::Const | K::Static => {
            let parts = cx.parts(cx.d);
            if !trait_impl {
                types.push(parts[if def.kind == K::Const { 2 } else { 1 }]);
            }
            lets(ast, parts[if def.kind == K::Const { 3 } else { 2 }], &mut types);
        }
        K::TypeAlias if matches!(parent.kind, K::Trait) || parent.kind == K::Impl && !trait_impl => types.push(cx.parts(cx.d)[3]),
        K::Struct | K::Union | K::Enum => {
            // Fields are no definitions.
            syntax::walk(ast, def.node, &mut |x| {
                let n = ast.nodes[x as usize];
                if n.kind == K::Field {
                    types.push(n.b);
                }
                true
            });
        }
        _ => return,
    }
    let most = cx.settings.type_complexity;
    for t in types {
        if t != 0 && score(ast, t, 1) > most {
            cx.emit(&TYPE_COMPLEXITY, (def.ast, t), "very complex type used. Consider factoring parts into `type` definitions", vec![]);
        }
    }
}

/// Whether `type_complexity` says something of the type, so that other lints leave it.
pub(crate) fn too_complex(ast: &Ast, t: Id, most: u64) -> bool {
    score(ast, t, 1) > most
}

fn lets(ast: &Ast, body: Id, types: &mut Vec<Id>) {
    if body == 0 {
        return;
    }
    syntax::walk(ast, body, &mut |x| {
        let n = ast.nodes[x as usize];
        if n.kind == K::Let {
            types.push(ast.list(n.a)[1]);
        }
        if n.kind == K::Closure {
            let l = ast.list(n.a);
            types.push(l[1]);
            if l[0] != 0 {
                types.extend(ast.list(l[0]).iter().filter(|&&p| ast.nodes[p as usize].kind == K::Param).map(|&p| ast.nodes[p as usize].b));
            }
        }
        // Items in the body are looked at by themselves.
        !matches!(n.kind, K::Fn | K::Struct | K::Enum | K::Impl | K::Mod | K::Trait)
    });
}

/// As clippy counts: references 1, named types 10 for each level of nesting, and more for functions.
fn score(ast: &Ast, x: Id, nest: u64) -> u64 {
    if x == 0 {
        return 0;
    }
    let n = ast.nodes[x as usize];
    let list = |at: u32| if at == 0 { &[][..] } else { ast.list(at) };
    let sum = |l: &[u32], nest| l.iter().map(|&y| score(ast, y, nest)).sum::<u64>();
    match n.kind {
        K::Infer => 1,
        K::Ref | K::RefMut | K::PtrConst | K::PtrMut => 1 + score(ast, n.a, nest),
        K::Path => {
            let args: u64 = list(n.a)
                .iter()
                .map(|&segment| {
                    let s = ast.nodes[segment as usize];
                    // `Fn(A, B) -> C` has a tuple of its parameters.
                    let sugar = s.b != 0 || ast.tokens.kind.get(s.tok as usize + 1) == Some(&b'(');
                    let tuple = if sugar { 10 * (nest + 1) + sum(list(s.a), nest + 2) } else { sum(list(s.a), nest + 1) };
                    tuple + score(ast, s.b, nest + 1)
                })
                .sum();
            10 * nest + args
        }
        K::TupleType => 10 * nest + sum(list(n.a), nest + 1),
        K::Slice | K::Array => 10 * nest + score(ast, n.a, nest + 1),
        K::FnPtr => {
            let params: u64 = list(n.a)
                .iter()
                .map(|&p| {
                    let p = ast.nodes[p as usize];
                    score(ast, if p.kind == K::Param { p.b } else { 0 }, nest + 1)
                })
                .sum();
            50 * nest + params + score(ast, n.b, nest + 1)
        }
        K::Dyn => {
            let bounds = list(n.a);
            // `for<'a>`, or a reference without a lifetime among the parameters of `Fn(&T)`, which is one.
            let elided = bounds.iter().any(|&b| {
                let b = ast.nodes[b as usize];
                b.kind == K::Bound && list(ast.nodes[b.a.max(1) as usize].a).iter().any(|&s| {
                    let s = ast.nodes[s as usize];
                    ast.tokens.kind.get(s.tok as usize + 1) == Some(&b'(') && list(s.a).iter().any(|&t| matches!(ast.nodes[t as usize].kind, K::Ref | K::RefMut) && ast.nodes[t as usize].b == 0)
                })
            });
            let for_all = elided || bounds.iter().any(|&b| ast.nodes[b as usize].kind == K::ForAll);
            let nest = nest + for_all as u64;
            let inner: u64 = bounds
                .iter()
                .map(|&b| {
                    let mut b = ast.nodes[b as usize];
                    if b.kind == K::ForAll {
                        b = ast.nodes[b.b as usize];
                    }
                    // The arguments of the trait, not the trait itself.
                    if b.kind == K::Bound { arguments(ast, b.a, nest) } else { 0 }
                })
                .sum();
            if for_all { 50 * (nest - 1) + inner } else { 20 * nest + inner }
        }
        K::Assoc => list(n.a).get(1).map_or(0, |&t| score(ast, t, nest)),
        K::Paren => score(ast, n.a, nest),
        _ => 0,
    }
}

/// The types that the path of a bound has: the trait itself is none.
fn arguments(ast: &Ast, path: Id, nest: u64) -> u64 {
    let n = ast.nodes[path as usize];
    if n.kind != K::Path {
        return 0;
    }
    let list = |at: u32| if at == 0 { &[][..] } else { ast.list(at) };
    list(n.a)
        .iter()
        .map(|&segment| {
            let s = ast.nodes[segment as usize];
            let args = |nest| list(s.a).iter().map(|&y| score(ast, y, nest)).sum::<u64>();
            if ast.tokens.kind.get(s.tok as usize + 1) != Some(&b'(') {
                return args(nest);
            }
            // A tuple of the parameters, and the result, which is `()` if none is written.
            10 * nest + args(nest + 1) + if s.b != 0 { score(ast, s.b, nest) } else { 10 * nest }
        })
        .sum()
}
