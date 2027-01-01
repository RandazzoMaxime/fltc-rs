//! `needless_lifetimes`: lifetimes of a function that could be left out altogether. Where `'_` would have to
//! stand in their place, that is another lint.

use ftl_resolve::To;
use ftl_syntax::Kind as K;
use ftl_syntax::ast::Id;

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint, syntax};

static NEEDLESS_LIFETIMES: Lint = lint("clippy::needless_lifetimes", Group::Complexity);

pub static RULES: &[Rule] = &[Rule { lints: &[&NEEDLESS_LIFETIMES], pass: Pass::Item(needless_lifetimes) }];

/// The places for lifetimes in a type: after `&` with the name or without one, and elsewhere by name.
#[derive(Default)]
struct Places {
    refs: Vec<Option<u32>>,
    named: Vec<u32>,
}

/// Whether the places of the type at `x` can all be seen, which adds them.
fn places(cx: &Cx, a: u32, x: Id, out: &mut Places) -> bool {
    let ast = cx.ast(a);
    let t = &ast.tokens;
    let mut all = true;
    if x == 0 {
        return true;
    }
    syntax::walk(ast, x, &mut |x| {
        let n = ast.nodes[x as usize];
        match n.kind {
            K::Ref | K::RefMut => out.refs.push((n.b != 0).then(|| t.data[n.b as usize])),
            K::Lifetime => out.named.push(t.data[n.tok as usize]),
            // Traits and pointers to functions have rules of their own.
            K::Dyn | K::ImplTrait | K::FnPtr | K::MacroCall => all = false,
            K::Path => {
                let res = cx.low.c.r.at(a, x);
                all &= res.rest() == 0 && !matches!(res.to(), To::SelfType(_));
                // A type whose lifetimes are not written has places that cannot be seen.
                if let To::Def(d) = res.to() {
                    let last = ast.list(n.a).last().map(|&s| ast.nodes[s as usize]);
                    let written = last.is_some_and(|s| s.a != 0 && ast.list(s.a).iter().any(|&y| ast.nodes[y as usize].kind == K::Lifetime));
                    all &= written || !has_lifetimes(cx, d);
                }
            }
            _ => {}
        }
        all
    });
    all
}

/// Whether the type is `impl Fn(..) -> ..`, and which lifetimes it names.
fn fn_sugar(cx: &Cx, a: u32, x: Id, kept: &mut Vec<u32>) -> bool {
    let ast = cx.ast(a);
    let t = &ast.tokens;
    if x == 0 || ast.nodes[x as usize].kind != K::ImplTrait {
        return false;
    }
    let mut sugar = false;
    syntax::walk(ast, x, &mut |x| {
        let n = ast.nodes[x as usize];
        match n.kind {
            K::Lifetime => kept.push(t.data[n.tok as usize]),
            K::Ref | K::RefMut if n.b != 0 => kept.push(t.data[n.b as usize]),
            K::Segment => sugar |= t.kind.get(n.tok as usize + 1) == Some(&b'('),
            _ => {}
        }
        true
    });
    sugar
}

fn has_lifetimes(cx: &Cx, d: u32) -> bool {
    let def = cx.def(d);
    if !matches!(def.kind, K::Struct | K::Enum | K::Union | K::TypeAlias | K::Trait) {
        return false;
    }
    let generics = cx.parts(d)[1];
    let ast = cx.ast(def.ast);
    generics != 0 && {
        let params = ast.nodes[generics as usize].a;
        params != 0 && ast.list(params).iter().any(|&p| ast.nodes[p as usize].kind == K::LifetimeParam)
    }
}

fn needless_lifetimes(cx: &mut Cx) {
    let def = cx.def(cx.d);
    if def.kind != K::Fn || def.node == 0 || cx.from_macro(def.ast) {
        return;
    }
    let a = def.ast;
    let ast = cx.ast(a);
    let t = &ast.tokens;
    let parts = cx.parts(cx.d);
    let generics = parts[1];
    // `async` functions keep theirs.
    let name = ast.nodes[def.node as usize].tok;
    if generics == 0 || (1..4).any(|k| name > k && cx.text_or(a, name - k - 1) == "async") {
        return;
    }
    let g = ast.nodes[generics as usize];
    let list = |at: u32| if at == 0 { &[][..] } else { ast.list(at) };
    let declared: Vec<(Id, u32)> = list(g.a)
        .iter()
        .filter(|&&p| ast.nodes[p as usize].kind == K::LifetimeParam && list(ast.nodes[p as usize].a).is_empty())
        .map(|&p| (p, ast.nodes[p as usize].tok))
        .collect();
    if declared.is_empty() {
        return;
    }
    // What bounds and `where` name stays.
    let mut kept = vec![];
    let bounds = list(g.a).iter().filter(|&&p| !declared.iter().any(|d| d.0 == p)).chain(list(g.b));
    for &b in bounds {
        syntax::walk(ast, b, &mut |x| {
            let n = ast.nodes[x as usize];
            if matches!(n.kind, K::Lifetime | K::Where | K::LifetimeParam) {
                kept.push(t.data[n.tok as usize]);
            }
            if matches!(n.kind, K::Ref | K::RefMut) && n.b != 0 {
                kept.push(t.data[n.b as usize]);
            }
            true
        });
    }
    let (mut inputs, mut output) = (Places::default(), Places::default());
    for &p in list(parts[2]) {
        let Some(p) = cx.low.c.r.strip(a, p) else { continue };
        let n = ast.nodes[p as usize];
        match n.kind {
            K::Param if places(cx, a, n.b, &mut inputs) => {}
            // `impl Fn(..)` elides by itself; what it names stays.
            K::Param if fn_sugar(cx, a, n.b, &mut kept) => {}
            // `&self` is where a lifetime left out comes from, which is not looked into.
            K::SelfParam if n.a & 5 == 0 && n.b == 0 => {}
            _ => return,
        }
    }
    if !places(cx, a, parts[3], &mut output) {
        return;
    }
    let mut elided = vec![];
    for &(_, tok) in &declared {
        let name = t.data[tok as usize];
        if kept.contains(&name) || inputs.named.contains(&name) || output.named.contains(&name) {
            continue;
        }
        let count = inputs.refs.iter().filter(|r| **r == Some(name)).count();
        let returned = output.refs.contains(&Some(name));
        // Something is left out in the result: only one place can be its source.
        let from_one = inputs.refs.len() + inputs.named.len() == 1;
        if count == 1 && (!returned && output.refs.is_empty() && output.named.is_empty() || returned && from_one) {
            elided.push(tok);
        }
    }
    let Some(&first) = elided.first() else { return };
    let names: Vec<&str> = elided.iter().map(|&k| cx.text(a, k)).collect();
    let names: Vec<String> = names.iter().map(|n| if n.starts_with('\'') { n.to_string() } else { format!("'{n}") }).collect();
    let text = format!("the following explicit lifetimes could be elided: {}", names.join(", "));
    cx.emit_at(&NEEDLESS_LIFETIMES, (a, def.node), first, text, vec![(NOWHERE, "help: elide the lifetimes".into())]);
}
