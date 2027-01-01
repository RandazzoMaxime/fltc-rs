//! What is named through `std` or `alloc` that the smaller library has too.

use ftl_resolve::{To, VALUE, MACRO, TYPE};
use ftl_syntax::Kind as K;
use ftl_syntax::ast::Id;

use crate::{Cx, Group, Lint, NOWHERE, Pass, Rule, lint};

static STD_CORE: Lint = lint("clippy::std_instead_of_core", Group::Restriction);
static STD_ALLOC: Lint = lint("clippy::std_instead_of_alloc", Group::Restriction);
static ALLOC_CORE: Lint = lint("clippy::alloc_instead_of_core", Group::Restriction);

pub static RULES: &[Rule] = &[Rule { lints: &[&STD_CORE, &STD_ALLOC, &ALLOC_CORE], pass: Pass::Item(paths) }];

/// What a path is for the lints: one that says something, one that names what only the larger library has,
/// or one that they do not look at.
#[derive(Clone, Copy)]
enum Found {
    Say(&'static Lint),
    Stays,
    Passed,
}

fn paths(cx: &mut Cx) {
    for (a, x) in crate::exprs::own_nodes(cx) {
        let ast = cx.ast(a);
        match ast.nodes[x as usize].kind {
            K::Path => path(cx, a, x),
            K::Use => import(cx, a, x),
            _ => {}
        }
    }
}

fn path(cx: &mut Cx, a: u32, x: Id) {
    let ast = cx.ast(a);
    let n = ast.nodes[x as usize];
    if n.b != 0 {
        return;
    }
    let names: Vec<u32> = ast.list(n.a).iter().map(|&s| ast.tokens.data[ast.nodes[s as usize].tok as usize]).collect();
    if let Found::Say(l) = judge(cx, &names) {
        let first = ast.nodes[ast.list(n.a)[0] as usize].tok;
        report(cx, a, x, first, l);
    }
}

fn import(cx: &mut Cx, a: u32, x: Id) {
    let ast = cx.ast(a);
    let parts = ast.list(ast.nodes[x as usize].a);
    let mut leaves = vec![];
    tree(cx, a, parts[1], &mut vec![], &mut leaves);
    let top = ast.nodes[parts[1] as usize];
    let said: Vec<&'static Lint> = leaves.iter().filter_map(|l| if let Found::Say(l) = l.0 { Some(l) } else { None }).collect();
    let Some(&one) = said.first() else { return };
    // One warning for braces that all say the same, at the name of the crate.
    let agreed = !leaves.iter().any(|l| matches!(l.0, Found::Stays)) && said.iter().all(|l| l.name == one.name);
    if top.a != 0 && (top.b == 0 || agreed) {
        let first = ast.nodes[ast.list(ast.nodes[top.a as usize].a)[0] as usize].tok;
        report(cx, a, x, first, one);
        return;
    }
    for (l, tok) in leaves {
        if let Found::Say(l) = l {
            report(cx, a, x, tok, l);
        }
    }
}

/// The leaves of a `use`, each with what to say and the token of its last name.
fn tree(cx: &mut Cx, a: u32, x: Id, path: &mut Vec<(u32, u32)>, out: &mut Vec<(Found, u32)>) {
    let ast = cx.ast(a);
    let n = ast.nodes[x as usize];
    let before = path.len();
    if n.a != 0 {
        for &s in ast.list(ast.nodes[n.a as usize].a) {
            let tok = ast.nodes[s as usize].tok;
            path.push((ast.tokens.data[tok as usize], tok));
        }
    }
    if n.b != 0 {
        for &y in ast.list(n.b) {
            tree(cx, a, y, path, out);
        }
    } else if let Some(&(_, mut tok)) = path.last() {
        let mut names: Vec<u32> = path.iter().map(|p| p.0).collect();
        // `{self}` is the module that is before it.
        if names.len() > 1 && cx.text_or(a, tok) == "self" {
            names.pop();
            tok = path[names.len() - 1].1;
        }
        out.push((judge(cx, &names), tok));
    }
    path.truncate(before);
}

fn report(cx: &mut Cx, a: u32, x: Id, tok: u32, l: &'static Lint) {
    let (from, to) = match l.name {
        "clippy::std_instead_of_core" => ("std", "core"),
        "clippy::std_instead_of_alloc" => ("std", "alloc"),
        _ => ("alloc", "core"),
    };
    let at = (u32::MAX, cx.low.c.r.s.token_at(a, tok));
    let help = format!("help: consider importing the item from `{to}`");
    cx.emit_shown(l, (a, x), at, format!("used import from `{from}` instead of `{to}`"), vec![(NOWHERE, help)]);
}

fn judge(cx: &mut Cx, names: &[u32]) -> Found {
    let from = names.first().map_or("", |&n| cx.low.c.r.s.names.get(n));
    if from != "std" && from != "alloc" || names.len() < 2 {
        return Found::Passed;
    }
    // The item that the path names, or the last one before what is not a module's.
    let Some((d, taken)) = lookup(cx, from, &names[1..]) else { return Found::Passed };
    let krate = cx.krate();
    let mut up = d;
    while up != 0 && cx.def(up).kind != K::File {
        if !cx.low.c.is_stable(up, krate) {
            return Found::Passed;
        }
        up = cx.def(up).parent;
    }
    let to = cx.crate_of(d);
    let l = match (from, to) {
        ("std", "core") => &STD_CORE,
        ("std", "alloc") => &STD_ALLOC,
        ("alloc", "core") => &ALLOC_CORE,
        _ => return Found::Stays,
    };
    // It has to be at the same place there.
    let to = if to == "core" { "core" } else { "alloc" };
    if lookup(cx, to, &names[1..=taken]) == Some((d, taken)) { Found::Say(l) } else { Found::Stays }
}

/// The definition that names lead to from the root of a library, and how many of them it took.
fn lookup(cx: &mut Cx, krate: &str, names: &[u32]) -> Option<(u32, usize)> {
    let r = &mut cx.low.c.r;
    let k = r.s.crates.iter().position(|c| c.unit.name == krate)?;
    let mut d = r.roots[k];
    let mut taken = 0;
    for &name in names {
        let scope = r.defs[d as usize].scope;
        if scope == 0 {
            break;
        }
        // One space at a time: that is how imports are followed.
        let found = [TYPE, VALUE, MACRO].into_iter().find_map(|space| match r.member(scope, name, space, 0).to() {
            To::Def(d) => Some(d),
            _ => None,
        });
        let Some(next) = found else { break };
        d = next;
        taken += 1;
    }
    (taken > 0).then_some((d, taken))
}
